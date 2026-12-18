//! NSGraphicsContext, NSColor, NSColorSpace, NSBezierPath, NSAffineTransform,
//! NSShadow, NSGradient. Drawing goes to the current CG context (a window's
//! backing store, a bitmap rep, or one handed in by the app).

use super::appearance;
use super::support::*;
use crate::frameworks::corefoundation::cf;
use crate::frameworks::coregraphics::cg::geom::CGAffineTransform;
use crate::frameworks::coregraphics::cg::{color as cgcolor, context as cg, path as cgpath};
use crate::frameworks::objc;
use std::cell::RefCell;
use std::sync::OnceLock;

// ---------------------------------------------------------------------------
// NSGraphicsContext

#[derive(Default)]
pub struct GfxState {
    pub cg: usize,
    pub flipped: bool,
    pub interpolation: i64,
    pub op: i64,
    pub antialias: bool,
}

thread_local! {
    static STACK: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

fn gs(obj: u64) -> Option<&'static mut GfxState> {
    st_of::<GfxState>(obj, "NSGraphicsContext")
}

/// A new (autoreleased) NSGraphicsContext wrapping `ctx`.
pub fn context_object(ctx: cf::CFTypeRef, flipped: bool) -> u64 {
    let obj = unsafe { objc::msg_send(class("NSGraphicsContext"), "alloc", &[]) };
    if let Some(s) = gs(obj) {
        if !ctx.is_null() {
            cf::retain(ctx);
        }
        s.cg = ctx as usize;
        s.flipped = flipped;
        s.antialias = true;
        s.interpolation = 0;
        s.op = 2;
    }
    objc::push_autorelease(obj)
}

pub fn cg_of(gctx: u64) -> cf::CFTypeRef {
    gs(gctx).map(|s| s.cg as cf::CFTypeRef).unwrap_or(std::ptr::null())
}

/// Make a context current for `ctx` (drawRect:, lockFocus).
pub fn push(ctx: cf::CFTypeRef, flipped: bool) -> u64 {
    let obj = context_object(ctx, flipped);
    retain_obj(obj);
    STACK.with(|s| s.borrow_mut().push(obj));
    obj
}
pub fn pop() {
    let o = STACK.with(|s| s.borrow_mut().pop());
    if let Some(o) = o {
        release_obj(o);
    }
}
pub fn current_obj() -> u64 {
    STACK.with(|s| s.borrow().last().copied().unwrap_or(0))
}
pub fn current_cg() -> cf::CFTypeRef {
    cg_of(current_obj())
}
pub fn current_flipped() -> bool {
    gs(current_obj()).map(|s| s.flipped).unwrap_or(false)
}

unsafe extern "C" fn g_current(_: u64, _: u64) -> u64 { current_obj() }
unsafe extern "C" fn g_set_current(_: u64, _: u64, ctx: u64) {
    retain_obj(ctx);
    let old = STACK.with(|s| {
        let mut s = s.borrow_mut();
        let old = s.pop();
        if ctx != 0 {
            s.push(ctx);
        }
        old
    });
    if let Some(o) = old {
        release_obj(o);
    }
}
unsafe extern "C" fn g_with_cg(_: u64, _: u64, ctx: u64, flipped: u8) -> u64 { context_object(ctx as cf::CFTypeRef, flipped != 0) }
unsafe extern "C" fn g_with_window(_: u64, _: u64, win: u64) -> u64 {
    context_object(super::window::backing_context(win), false)
}
unsafe extern "C" fn g_with_rep(_: u64, _: u64, rep: u64) -> u64 {
    context_object(super::image::bitmap_rep_context(rep), false)
}
unsafe extern "C" fn g_save_class(_: u64, _: u64) {
    let cur = current_obj();
    let ctx = cg_of(cur);
    let fl = current_flipped();
    if !ctx.is_null() {
        unsafe { cg::CGContextSaveGState(ctx) };
    }
    // The pushed copy marks the level so restore pops back to `cur`.
    push(ctx, fl);
}
unsafe extern "C" fn g_restore_class(_: u64, _: u64) {
    let ctx = current_cg();
    pop();
    if !ctx.is_null() {
        unsafe { cg::CGContextRestoreGState(ctx) };
    }
}
unsafe extern "C" fn g_save(this: u64, _: u64) {
    let c = cg_of(this);
    if !c.is_null() {
        unsafe { cg::CGContextSaveGState(c) };
    }
}
unsafe extern "C" fn g_restore(this: u64, _: u64) {
    let c = cg_of(this);
    if !c.is_null() {
        unsafe { cg::CGContextRestoreGState(c) };
    }
}
unsafe extern "C" fn g_cg(this: u64, _: u64) -> u64 { cg_of(this) as u64 }
unsafe extern "C" fn g_flipped(this: u64, _: u64) -> u64 { yes(gs(this).map(|s| s.flipped).unwrap_or(false)) }
unsafe extern "C" fn g_set_aa(this: u64, _: u64, f: u64) {
    let c = cg_of(this);
    if let Some(s) = gs(this) {
        s.antialias = f & 0xff != 0;
    }
    if !c.is_null() {
        unsafe { cg::CGContextSetShouldAntialias(c, f & 0xff != 0) };
    }
}
unsafe extern "C" fn g_aa(this: u64, _: u64) -> u64 { yes(gs(this).map(|s| s.antialias).unwrap_or(true)) }
unsafe extern "C" fn g_set_interp(this: u64, _: u64, v: i64) {
    if let Some(s) = gs(this) {
        s.interpolation = v;
    }
}
unsafe extern "C" fn g_interp(this: u64, _: u64) -> i64 { gs(this).map(|s| s.interpolation).unwrap_or(0) }
unsafe extern "C" fn g_set_op(this: u64, _: u64, v: i64) {
    if let Some(s) = gs(this) {
        s.op = v;
    }
    let c = cg_of(this);
    if !c.is_null() {
        unsafe { cg::CGContextSetBlendMode(c, op_to_blend(v) as u32) };
    }
}
fn op_to_blend(op: i64) -> i32 {
    match op {
        0 => 16, // clear
        1 => 17, // copy
        2 => 0,  // sourceOver
        3 => 18, // sourceIn
        4 => 19, // sourceOut
        5 => 20, // sourceAtop
        6 => 21, // destinationOver
        7 => 22, // destinationIn
        8 => 23, // destinationOut
        9 => 24, // destinationAtop
        10 => 25, // xor
        11 => 26, // plusDarker
        13 => 27, // plusLighter
        14 => 1, // multiply
        15 => 2, // screen
        _ => 0,
    }
}
unsafe extern "C" fn g_op(this: u64, _: u64) -> i64 { gs(this).map(|s| s.op).unwrap_or(2) }
unsafe extern "C" fn g_dealloc(this: u64, sel: u64) {
    let c = gs(this).map(|s| s.cg).unwrap_or(0);
    if c != 0 {
        cf::release(c as cf::CFTypeRef);
    }
    unsafe { slot_dealloc(this, sel) };
}

// ---------------------------------------------------------------------------
// Theme palette (Obuntu's current theme, ~/.config/obuntu/current/shell.json)

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: [f64; 4],
    pub surface: [f64; 4],
    pub fg: [f64; 4],
    pub muted: [f64; 4],
    pub accent: [f64; 4],
    pub border: [f64; 4],
}

fn hex(s: &str) -> Option<[f64; 4]> {
    let h = s.trim().trim_start_matches('#');
    if h.len() < 6 {
        return None;
    }
    let p = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok().map(|v| v as f64 / 255.0);
    let a = if h.len() >= 8 { p(6)? } else { 1.0 };
    Some([p(0)?, p(2)?, p(4)?, a])
}

fn json_str(text: &str, key: &str) -> Option<String> {
    let k = format!("\"{key}\"");
    let i = text.find(&k)?;
    let rest = &text[i + k.len()..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    Some(rest[..rest.find('"')?].to_string())
}

pub fn palette() -> Palette {
    let dark = appearance::is_dark();
    let default = if dark {
        Palette {
            bg: [0.118, 0.118, 0.125, 1.0],
            surface: [0.165, 0.165, 0.176, 1.0],
            fg: [0.92, 0.92, 0.93, 1.0],
            muted: [0.6, 0.6, 0.63, 1.0],
            accent: [0.04, 0.52, 1.0, 1.0],
            border: [1.0, 1.0, 1.0, 0.1],
        }
    } else {
        Palette {
            bg: [0.925, 0.925, 0.93, 1.0],
            surface: [1.0, 1.0, 1.0, 1.0],
            fg: [0.0, 0.0, 0.0, 0.85],
            muted: [0.0, 0.0, 0.0, 0.5],
            accent: [0.0, 0.48, 1.0, 1.0],
            border: [0.0, 0.0, 0.0, 0.1],
        }
    };
    static THEME: OnceLock<Option<(bool, Palette)>> = OnceLock::new();
    let t = THEME.get_or_init(|| {
        let home = std::env::var("HOME").ok()?;
        let text = std::fs::read_to_string(format!("{home}/.config/obuntu/current/shell.json")).ok()?;
        let is_dark = json_str(&text, "appearance").map(|a| a != "light").unwrap_or(true);
        Some((
            is_dark,
            Palette {
                bg: json_str(&text, "bg").and_then(|s| hex(&s))?,
                surface: json_str(&text, "surface").and_then(|s| hex(&s)).unwrap_or([0.2, 0.2, 0.2, 1.0]),
                fg: json_str(&text, "fg").and_then(|s| hex(&s)).unwrap_or([0.9, 0.9, 0.9, 1.0]),
                muted: json_str(&text, "muted").and_then(|s| hex(&s)).unwrap_or([0.6, 0.6, 0.6, 1.0]),
                accent: json_str(&text, "accent").and_then(|s| hex(&s)).unwrap_or([0.0, 0.48, 1.0, 1.0]),
                border: json_str(&text, "border").and_then(|s| hex(&s)).unwrap_or([0.5, 0.5, 0.5, 0.3]),
            },
        ))
    });
    match t {
        Some((d, p)) if *d == dark => *p,
        Some((_, p)) => Palette { accent: p.accent, ..default },
        None => default,
    }
}

// ---------------------------------------------------------------------------
// NSColor

#[derive(Default)]
pub struct ColorState {
    rgba: [f64; 4],
    cg: usize,
    system: Option<&'static str>,
    white: bool,
    pattern: u64,
}

fn cs(obj: u64) -> Option<&'static mut ColorState> {
    st_of::<ColorState>(obj, "NSColor")
}

pub fn make_color(r: f64, g: f64, b: f64, a: f64) -> u64 {
    let obj = unsafe { objc::msg_send(class("NSColor"), "alloc", &[]) };
    if let Some(s) = cs(obj) {
        s.rgba = [r, g, b, a];
    }
    obj
}
fn make_auto(r: f64, g: f64, b: f64, a: f64) -> u64 {
    objc::push_autorelease(make_color(r, g, b, a))
}
fn make_white(w: f64, a: f64) -> u64 {
    let c = make_color(w, w, w, a);
    if let Some(s) = cs(c) {
        s.white = true;
    }
    objc::push_autorelease(c)
}

/// System colors resolve against the current appearance each time they are used.
fn system_rgba(name: &str) -> [f64; 4] {
    let p = palette();
    let dark = appearance::is_dark();
    let a = |c: [f64; 4], alpha: f64| [c[0], c[1], c[2], c[3] * alpha];
    match name {
        "windowBackgroundColor" | "underPageBackgroundColor" | "windowFrameColor" => p.bg,
        "controlBackgroundColor" | "textBackgroundColor" | "controlColor" | "alternatingContentBackground0" => p.surface,
        "labelColor" | "textColor" | "controlTextColor" | "headerTextColor" | "windowFrameTextColor" | "selectedMenuItemTextColor" | "selectedControlTextColor" => p.fg,
        "secondaryLabelColor" | "placeholderTextColor" => a(p.fg, 0.55),
        "tertiaryLabelColor" | "disabledControlTextColor" => a(p.fg, 0.26),
        "quaternaryLabelColor" => a(p.fg, 0.1),
        "separatorColor" | "gridColor" => p.border,
        "controlAccentColor" | "alternateSelectedControlColor" | "selectedContentBackgroundColor" | "keyboardFocusIndicatorColor" | "linkColor" | "selectedMenuItemColor" => p.accent,
        "selectedTextBackgroundColor" | "selectedControlColor" | "findHighlightColor" => a(p.accent, 0.4),
        "unemphasizedSelectedContentBackgroundColor" | "unemphasizedSelectedTextBackgroundColor" => if dark { [0.27, 0.27, 0.28, 1.0] } else { [0.86, 0.86, 0.86, 1.0] },
        "selectedTextColor" | "unemphasizedSelectedTextColor" | "alternateSelectedControlTextColor" => p.fg,
        "alternatingContentBackground1" => if dark { [1.0, 1.0, 1.0, 0.03] } else { [0.96, 0.96, 0.96, 1.0] },
        "scrollBarColor" | "knobColor" | "selectedKnobColor" => a(p.fg, 0.35),
        "highlightColor" => if dark { [0.7, 0.7, 0.7, 1.0] } else { [1.0, 1.0, 1.0, 1.0] },
        "shadowColor" => [0.0, 0.0, 0.0, 1.0],
        "controlHighlightColor" | "controlLightHighlightColor" => [1.0, 1.0, 1.0, 1.0],
        "controlShadowColor" | "controlDarkShadowColor" => [0.0, 0.0, 0.0, 1.0],
        "systemBlueColor" => if dark { [0.04, 0.52, 1.0, 1.0] } else { [0.0, 0.48, 1.0, 1.0] },
        "systemRedColor" => if dark { [1.0, 0.27, 0.23, 1.0] } else { [1.0, 0.23, 0.19, 1.0] },
        "systemGreenColor" => if dark { [0.19, 0.82, 0.35, 1.0] } else { [0.2, 0.78, 0.35, 1.0] },
        "systemOrangeColor" => [1.0, 0.62, 0.04, 1.0],
        "systemYellowColor" => [1.0, 0.84, 0.04, 1.0],
        "systemPurpleColor" => [0.75, 0.35, 0.95, 1.0],
        "systemPinkColor" => [1.0, 0.22, 0.37, 1.0],
        "systemTealColor" => [0.35, 0.78, 0.98, 1.0],
        "systemIndigoColor" => [0.37, 0.36, 0.9, 1.0],
        "systemBrownColor" => [0.64, 0.52, 0.37, 1.0],
        "systemMintColor" => [0.0, 0.78, 0.75, 1.0],
        "systemCyanColor" => [0.2, 0.68, 0.9, 1.0],
        "systemGrayColor" => [0.56, 0.56, 0.58, 1.0],
        "systemFillColor" => a(p.fg, 0.1),
        "secondarySystemFillColor" => a(p.fg, 0.08),
        "tertiarySystemFillColor" => a(p.fg, 0.05),
        "quaternarySystemFillColor" => a(p.fg, 0.03),
        _ => [0.5, 0.5, 0.5, 1.0],
    }
}

fn system_color(name: &'static str) -> u64 {
    let obj = unsafe { objc::msg_send(class("NSColor"), "alloc", &[]) };
    if let Some(s) = cs(obj) {
        s.system = Some(name);
        s.rgba = system_rgba(name);
    }
    objc::push_autorelease(obj)
}

/// RGBA of an NSColor (system colors resolved for the current appearance).
pub fn rgba_of(obj: u64) -> [f64; 4] {
    match cs(obj) {
        Some(s) => match s.system {
            Some(n) => system_rgba(n),
            None => s.rgba,
        },
        None => {
            // A Mac NSColor subclass: ask it.
            if obj != 0 && responds(obj, "redComponent") {
                let c = unsafe { objc::msg_send(obj, "colorUsingColorSpace:", &[srgb_space()]) };
                let c = if c != 0 { c } else { obj };
                unsafe { [get_f(c, "redComponent"), get_f(c, "greenComponent"), get_f(c, "blueComponent"), get_f(c, "alphaComponent")] }
            } else {
                [0.0, 0.0, 0.0, 1.0]
            }
        }
    }
}

pub fn window_background_color() -> u64 {
    system_color("windowBackgroundColor")
}
unsafe extern "C" fn c_catalog(_c: u64, _: u64, _cat: u64, name: u64) -> u64 {
    let n = text(name);
    let obj = unsafe { objc::msg_send(class("NSColor"), "alloc", &[]) };
    if let Some(s) = cs(obj) {
        s.rgba = system_rgba(&n);
    }
    objc::push_autorelease(obj)
}
pub fn label_color() -> u64 {
    system_color("labelColor")
}
/// CGColor (autoreleased) for the current label color.
pub fn label_cgcolor() -> u64 {
    let [r, g, b, a] = system_rgba("labelColor");
    let c = unsafe { cgcolor::CGColorCreateGenericRGB(r, g, b, a) };
    objc::push_autorelease(c as u64)
}

macro_rules! sys {
    ($($fn_name:ident => $name:literal),* $(,)?) => {
        $(unsafe extern "C" fn $fn_name(_: u64, _: u64) -> u64 { system_color($name) })*
        const SYSTEM_SELECTORS: &[(&str, unsafe extern "C" fn(u64, u64) -> u64)] = &[$(($name, $fn_name)),*];
    };
}
sys! {
    s1 => "windowBackgroundColor", s2 => "underPageBackgroundColor", s3 => "controlBackgroundColor",
    s4 => "textBackgroundColor", s5 => "controlColor", s6 => "labelColor", s7 => "textColor",
    s8 => "controlTextColor", s9 => "headerTextColor", s10 => "windowFrameTextColor",
    s11 => "secondaryLabelColor", s12 => "placeholderTextColor", s13 => "tertiaryLabelColor",
    s14 => "disabledControlTextColor", s15 => "quaternaryLabelColor", s16 => "separatorColor",
    s17 => "gridColor", s18 => "controlAccentColor", s19 => "alternateSelectedControlColor",
    s20 => "selectedContentBackgroundColor", s21 => "keyboardFocusIndicatorColor", s22 => "linkColor",
    s23 => "selectedMenuItemColor", s24 => "selectedTextBackgroundColor", s25 => "selectedControlColor",
    s26 => "findHighlightColor", s27 => "unemphasizedSelectedContentBackgroundColor",
    s28 => "unemphasizedSelectedTextBackgroundColor", s29 => "selectedTextColor",
    s30 => "unemphasizedSelectedTextColor", s31 => "alternateSelectedControlTextColor",
    s32 => "scrollBarColor", s33 => "knobColor", s34 => "selectedKnobColor", s35 => "highlightColor",
    s36 => "shadowColor", s37 => "controlHighlightColor", s38 => "controlLightHighlightColor",
    s39 => "controlShadowColor", s40 => "controlDarkShadowColor", s41 => "systemBlueColor",
    s42 => "systemRedColor", s43 => "systemGreenColor", s44 => "systemOrangeColor",
    s45 => "systemYellowColor", s46 => "systemPurpleColor", s47 => "systemPinkColor",
    s48 => "systemTealColor", s49 => "systemIndigoColor", s50 => "systemBrownColor",
    s51 => "systemMintColor", s52 => "systemCyanColor", s53 => "systemGrayColor",
    s54 => "systemFillColor", s55 => "secondarySystemFillColor", s56 => "tertiarySystemFillColor",
    s57 => "quaternarySystemFillColor", s58 => "windowFrameColor", s59 => "selectedMenuItemTextColor",
    s60 => "selectedControlTextColor",
}

fn fixed(slot: &'static OnceLock<u64>, r: f64, g: f64, b: f64, a: f64) -> u64 {
    *slot.get_or_init(|| {
        let c = make_color(r, g, b, a);
        c
    })
}
macro_rules! fixed_colors {
    ($($fn_name:ident, $sel:literal => [$r:expr, $g:expr, $b:expr, $a:expr]),* $(,)?) => {
        $(unsafe extern "C" fn $fn_name(_: u64, _: u64) -> u64 {
            static S: OnceLock<u64> = OnceLock::new();
            fixed(&S, $r, $g, $b, $a)
        })*
        const FIXED_SELECTORS: &[(&str, unsafe extern "C" fn(u64, u64) -> u64)] = &[$(($sel, $fn_name)),*];
    };
}
fixed_colors! {
    f_black, "blackColor" => [0.0, 0.0, 0.0, 1.0],
    f_white, "whiteColor" => [1.0, 1.0, 1.0, 1.0],
    f_clear, "clearColor" => [0.0, 0.0, 0.0, 0.0],
    f_red, "redColor" => [1.0, 0.0, 0.0, 1.0],
    f_green, "greenColor" => [0.0, 1.0, 0.0, 1.0],
    f_blue, "blueColor" => [0.0, 0.0, 1.0, 1.0],
    f_yellow, "yellowColor" => [1.0, 1.0, 0.0, 1.0],
    f_orange, "orangeColor" => [1.0, 0.5, 0.0, 1.0],
    f_purple, "purpleColor" => [0.5, 0.0, 0.5, 1.0],
    f_brown, "brownColor" => [0.6, 0.4, 0.2, 1.0],
    f_cyan, "cyanColor" => [0.0, 1.0, 1.0, 1.0],
    f_magenta, "magentaColor" => [1.0, 0.0, 1.0, 1.0],
    f_gray, "grayColor" => [0.5, 0.5, 0.5, 1.0],
    f_light, "lightGrayColor" => [2.0 / 3.0, 2.0 / 3.0, 2.0 / 3.0, 1.0],
    f_dark, "darkGrayColor" => [1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0, 1.0],
}

unsafe extern "C" fn c_rgba(_: u64, _: u64, r: f64, g: f64, b: f64, a: f64) -> u64 { make_auto(r, g, b, a) }
unsafe extern "C" fn c_white(_: u64, _: u64, w: f64, a: f64) -> u64 { make_white(w, a) }
unsafe extern "C" fn c_hsb(_: u64, _: u64, h: f64, s: f64, v: f64, a: f64) -> u64 {
    let (r, g, b) = hsb_to_rgb(h, s, v);
    make_auto(r, g, b, a)
}
fn hsb_to_rgb(h: f64, s: f64, v: f64) -> (f64, f64, f64) {
    let h = (h.fract() + 1.0).fract() * 6.0;
    let i = h.floor();
    let f = h - i;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    match i as i32 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}
fn rgb_to_hsb(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0) / 6.0
    } else if max == g {
        ((b - r) / d + 2.0) / 6.0
    } else {
        ((r - g) / d + 4.0) / 6.0
    };
    let s = if max == 0.0 { 0.0 } else { d / max };
    (h, s, max)
}
unsafe extern "C" fn c_cg(_: u64, _: u64, cgc: u64) -> u64 {
    if cgc == 0 {
        return 0;
    }
    let n = unsafe { cgcolor::CGColorGetNumberOfComponents(cgc as cf::CFTypeRef) };
    let p = unsafe { cgcolor::CGColorGetComponents(cgc as cf::CFTypeRef) };
    if p.is_null() {
        return make_auto(0.0, 0.0, 0.0, 1.0);
    }
    let comps = unsafe { std::slice::from_raw_parts(p, n) };
    match comps {
        [w, a] => make_white(*w, *a),
        [r, g, b, a] => make_auto(*r, *g, *b, *a),
        [r, g, b, a, ..] => make_auto(*r, *g, *b, *a),
        _ => make_auto(0.0, 0.0, 0.0, 1.0),
    }
}
unsafe extern "C" fn c_components(_: u64, _: u64, _space: u64, comps: *const f64, n: i64) -> u64 {
    if comps.is_null() {
        return make_auto(0.0, 0.0, 0.0, 1.0);
    }
    let c = unsafe { std::slice::from_raw_parts(comps, n.max(0) as usize) };
    match c {
        [w, a] => make_white(*w, *a),
        [r, g, b, a, ..] => make_auto(*r, *g, *b, *a),
        [r, g, b] => make_auto(*r, *g, *b, 1.0),
        _ => make_auto(0.0, 0.0, 0.0, 1.0),
    }
}
unsafe extern "C" fn c_pattern(_: u64, _: u64, img: u64) -> u64 {
    let c = make_color(0.5, 0.5, 0.5, 1.0);
    retain_obj(img);
    if let Some(s) = cs(c) {
        s.pattern = img;
    }
    objc::push_autorelease(c)
}
unsafe extern "C" fn c_named_in_bundle(name: u64, bundle: u64) -> u64 {
    let n = text(name);
    if !n.is_empty() {
        if let Some((r, g, b, a)) = super::car::load_car_color_in_bundle(&n, bundle, super::appearance::is_dark()) {
            return make_auto(r, g, b, a);
        }
    }
    let sel = format!("{n}Color");
    for (s, f) in SYSTEM_SELECTORS {
        if *s == sel || *s == n {
            return unsafe { f(0, 0) };
        }
    }
    let lower = n.to_ascii_lowercase();
    if lower.contains("background")
        || lower.contains("surface")
        || lower.contains("canvas")
        || lower.contains("window")
        || lower.contains("sidebar")
        || lower.contains("sheet")
    {
        return system_color("windowBackgroundColor");
    }
    if lower.contains("border") || lower.contains("separator") || lower.contains("divider") {
        return system_color("separatorColor");
    }
    if lower.contains("secondary") || lower.contains("tertiary") || lower.contains("muted") {
        return system_color("secondaryLabelColor");
    }
    if lower.contains("text") || lower.contains("foreground") || lower.contains("label") || lower.contains("icon") {
        return system_color("labelColor");
    }
    system_color("controlAccentColor")
}
unsafe extern "C" fn c_named(_: u64, _: u64, name: u64) -> u64 {
    unsafe { c_named_in_bundle(name, 0) }
}
unsafe extern "C" fn c_named_bundle(_: u64, _: u64, name: u64, bundle: u64) -> u64 {
    unsafe { c_named_in_bundle(name, bundle) }
}
unsafe extern "C" fn c_dynamic(_: u64, _: u64, _name: u64, provider: u64) -> u64 {
    // Ask the provider for the current appearance once.
    let app = super::appearance::app_effective();
    let c = super::call_block1(provider, app);
    if c != 0 { c } else { system_color("labelColor") }
}
unsafe extern "C" fn c_alternating(_: u64, _: u64) -> u64 {
    array_of(&[system_color("alternatingContentBackground0"), system_color("alternatingContentBackground1")])
}
unsafe extern "C" fn c_ignores_alpha(_: u64, _: u64) -> u64 { 1 }

fn apply(this: u64, fill: bool, stroke: bool) {
    let ctx = current_cg();
    if ctx.is_null() {
        return;
    }
    let [r, g, b, a] = rgba_of(this);
    unsafe {
        if fill {
            cg::CGContextSetRGBFillColor(ctx, r, g, b, a);
        }
        if stroke {
            cg::CGContextSetRGBStrokeColor(ctx, r, g, b, a);
        }
    }
}
unsafe extern "C" fn i_set(this: u64, _: u64) { apply(this, true, true); }
unsafe extern "C" fn i_set_fill(this: u64, _: u64) { apply(this, true, false); }
unsafe extern "C" fn i_set_stroke(this: u64, _: u64) { apply(this, false, true); }
unsafe extern "C" fn i_with_alpha(this: u64, _: u64, a: f64) -> u64 {
    let [r, g, b, _] = rgba_of(this);
    make_auto(r, g, b, a)
}
unsafe extern "C" fn i_r(this: u64, _: u64) -> f64 { rgba_of(this)[0] }
unsafe extern "C" fn i_g(this: u64, _: u64) -> f64 { rgba_of(this)[1] }
unsafe extern "C" fn i_b(this: u64, _: u64) -> f64 { rgba_of(this)[2] }
unsafe extern "C" fn i_a(this: u64, _: u64) -> f64 { rgba_of(this)[3] }
unsafe extern "C" fn i_w(this: u64, _: u64) -> f64 {
    let c = rgba_of(this);
    0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2]
}
unsafe extern "C" fn i_hue(this: u64, _: u64) -> f64 {
    let c = rgba_of(this);
    rgb_to_hsb(c[0], c[1], c[2]).0
}
unsafe extern "C" fn i_sat(this: u64, _: u64) -> f64 {
    let c = rgba_of(this);
    rgb_to_hsb(c[0], c[1], c[2]).1
}
unsafe extern "C" fn i_bri(this: u64, _: u64) -> f64 {
    let c = rgba_of(this);
    rgb_to_hsb(c[0], c[1], c[2]).2
}
unsafe extern "C" fn i_get_rgba(this: u64, _: u64, r: *mut f64, g: *mut f64, b: *mut f64, a: *mut f64) {
    let c = rgba_of(this);
    for (p, v) in [(r, c[0]), (g, c[1]), (b, c[2]), (a, c[3])] {
        if !p.is_null() {
            unsafe { *p = v };
        }
    }
}
unsafe extern "C" fn i_get_white(this: u64, s: u64, w: *mut f64, a: *mut f64) {
    if !w.is_null() {
        unsafe { *w = i_w(this, s) };
    }
    if !a.is_null() {
        unsafe { *a = rgba_of(this)[3] };
    }
}
unsafe extern "C" fn i_get_hsba(this: u64, _: u64, h: *mut f64, s: *mut f64, b: *mut f64, a: *mut f64) {
    let c = rgba_of(this);
    let (hh, ss, bb) = rgb_to_hsb(c[0], c[1], c[2]);
    for (p, v) in [(h, hh), (s, ss), (b, bb), (a, c[3])] {
        if !p.is_null() {
            unsafe { *p = v };
        }
    }
}
unsafe extern "C" fn i_get_components(this: u64, _: u64, out: *mut f64) {
    if out.is_null() {
        return;
    }
    let c = rgba_of(this);
    for (i, v) in c.iter().enumerate() {
        unsafe { *out.add(i) = *v };
    }
}
unsafe extern "C" fn i_ncomp(_: u64, _: u64) -> i64 { 4 }
unsafe extern "C" fn i_cg(this: u64, _: u64) -> u64 {
    let [r, g, b, a] = rgba_of(this);
    let Some(s) = cs(this) else {
        let c = unsafe { cgcolor::CGColorCreateGenericRGB(r, g, b, a) };
        return objc::push_autorelease(c as u64);
    };
    if s.system.is_some() || s.cg == 0 {
        if s.cg != 0 {
            cf::release(s.cg as cf::CFTypeRef);
        }
        s.cg = unsafe { cgcolor::CGColorCreateGenericRGB(r, g, b, a) } as usize;
    }
    s.cg as u64
}
unsafe extern "C" fn i_self(this: u64, _: u64, _: u64) -> u64 { this }
unsafe extern "C" fn i_self0(this: u64, _: u64) -> u64 { this }
unsafe extern "C" fn i_resolved(this: u64, _: u64, _: u64) -> u64 {
    let [r, g, b, a] = rgba_of(this);
    make_auto(r, g, b, a)
}
unsafe extern "C" fn i_space(_: u64, _: u64) -> u64 { srgb_space() }
unsafe extern "C" fn i_space_name(this: u64, _: u64) -> u64 {
    let n = match cs(this) {
        Some(s) if s.system.is_some() => "NSNamedColorSpace",
        Some(s) if s.white => "NSCalibratedWhiteColorSpace",
        Some(s) if s.pattern != 0 => "NSPatternColorSpace",
        _ => "NSCalibratedRGBColorSpace",
    };
    ns(n)
}
unsafe extern "C" fn i_type(this: u64, _: u64) -> i64 {
    match cs(this) {
        Some(s) if s.system.is_some() => 2,
        Some(s) if s.pattern != 0 => 1,
        _ => 0,
    }
}
unsafe extern "C" fn i_catalog(this: u64, _: u64) -> u64 {
    if cs(this).and_then(|s| s.system).is_some() { ns("System") } else { 0 }
}
unsafe extern "C" fn i_color_name(this: u64, _: u64) -> u64 {
    match cs(this).and_then(|s| s.system) {
        Some(n) => ns(n),
        None => 0,
    }
}
unsafe extern "C" fn i_pattern(this: u64, _: u64) -> u64 { cs(this).map(|s| s.pattern).unwrap_or(0) }
unsafe extern "C" fn i_blend(this: u64, _: u64, f: f64, other: u64) -> u64 {
    let a = rgba_of(this);
    let b = rgba_of(other);
    let m = |i: usize| a[i] + (b[i] - a[i]) * f;
    make_auto(m(0), m(1), m(2), m(3))
}
unsafe extern "C" fn i_highlight(this: u64, s: u64, level: f64) -> u64 { unsafe { i_blend(this, s, level, f_white(0, 0)) } }
unsafe extern "C" fn i_shadow(this: u64, s: u64, level: f64) -> u64 { unsafe { i_blend(this, s, level, f_black(0, 0)) } }
unsafe extern "C" fn i_effect(this: u64, _: u64, effect: i64) -> u64 {
    let c = rgba_of(this);
    let k = match effect {
        1 => 0.85, // pressed
        2 => 0.9,  // deep pressed
        3 => 1.0,
        4 => 1.1,  // rollover
        _ => 1.0,
    };
    make_auto((c[0] * k).min(1.0), (c[1] * k).min(1.0), (c[2] * k).min(1.0), c[3])
}
unsafe extern "C" fn i_is_equal(this: u64, _: u64, other: u64) -> u64 {
    if this == other {
        return 1;
    }
    if other == 0 || !is_kind(other, "NSColor") {
        return 0;
    }
    yes(rgba_of(this) == rgba_of(other))
}
unsafe extern "C" fn i_hash(this: u64, _: u64) -> u64 {
    let c = rgba_of(this);
    c.iter().fold(17u64, |h, v| h.wrapping_mul(31).wrapping_add((v * 255.0) as u64))
}
unsafe extern "C" fn i_copy(this: u64, _: u64, _: u64) -> u64 {
    retain_obj(this);
    this
}
unsafe extern "C" fn i_desc(this: u64, _: u64) -> u64 {
    let c = rgba_of(this);
    ns(&format!("sRGB IEC61966-2.1 colorspace {} {} {} {}", c[0], c[1], c[2], c[3]))
}
unsafe extern "C" fn i_swatch(this: u64, _: u64, r: NSRect) {
    apply(this, true, false);
    fill_rect(r);
}
fn parse_coder_floats(coder: u64, key: &str) -> Vec<f64> {
    if let Some(s) = super::nib::coder_string(coder, key) {
        let vals: Vec<f64> = s
            .trim_matches('\0')
            .split_whitespace()
            .filter_map(|p| p.parse::<f64>().ok())
            .collect();
        if !vals.is_empty() {
            return vals;
        }
    }
    let obj = super::nib::coder_object(coder, key);
    if obj != 0 && is_kind(obj, "NSData") {
        let len = unsafe { objc::msg_send(obj, "length", &[]) } as usize;
        let ptr = unsafe { objc::msg_send(obj, "bytes", &[]) } as *const u8;
        if len > 0 && !ptr.is_null() {
            let bytes = unsafe { std::slice::from_raw_parts(ptr, len.min(256)) };
            if let Ok(s) = std::str::from_utf8(bytes) {
                return s
                    .trim_matches('\0')
                    .split_whitespace()
                    .filter_map(|p| p.parse::<f64>().ok())
                    .collect();
            }
        }
    }
    Vec::new()
}

unsafe extern "C" fn i_init_coder(this: u64, _: u64, coder: u64) -> u64 {
    let space = super::nib::coder_int(coder, "NSColorSpace").unwrap_or(0);
    if let Some(name) = super::nib::coder_string(coder, "NSColorName") {
        if let Some(s) = cs(this) {
            s.system = Some(Box::leak(name.into_boxed_str()));
            s.rgba = system_rgba(s.system.unwrap());
            return this;
        }
    }
    if space == 3 {
        let vals = parse_coder_floats(coder, "NSWhite");
        if !vals.is_empty() {
            let w = vals[0].clamp(0.0, 1.0);
            let a = vals.get(1).copied().unwrap_or(1.0).clamp(0.0, 1.0);
            if let Some(s) = cs(this) {
                s.rgba = [w, w, w, a];
                s.white = true;
            }
            return this;
        }
    }
    let rgb = parse_coder_floats(coder, "NSRGB");
    if rgb.len() >= 3 {
        let a = rgb.get(3).copied().unwrap_or(1.0).clamp(0.0, 1.0);
        if let Some(s) = cs(this) {
            s.rgba = [rgb[0].clamp(0.0, 1.0), rgb[1].clamp(0.0, 1.0), rgb[2].clamp(0.0, 1.0), a];
        }
        return this;
    }
    // Fallback: use current appearance's labelColor rather than opaque black on dark UI.
    if let Some(s) = cs(this) {
        s.system = Some("labelColor");
        s.rgba = system_rgba("labelColor");
    }
    this
}

unsafe extern "C" fn i_dealloc(this: u64, sel: u64) {
    if let Some(s) = cs(this) {
        if s.cg != 0 {
            cf::release(s.cg as cf::CFTypeRef);
        }
        release_obj(s.pattern);
    }
    unsafe { slot_dealloc(this, sel) };
}

// ---------------------------------------------------------------------------
// NSColorSpace

#[derive(Default)]
struct SpaceState {
    cg: usize,
    model: i64,
    name: &'static str,
}
fn space(name: &'static str, model: i64) -> u64 {
    let obj = unsafe { objc::msg_send(class("NSColorSpace"), "alloc", &[]) };
    if let Some(s) = st::<SpaceState>(obj) {
        s.name = name;
        s.model = model;
        s.cg = if model == 0 { (unsafe { cgcolor::CGColorSpaceCreateDeviceGray() }) as usize } else { (unsafe { cgcolor::CGColorSpaceCreateDeviceRGB() }) as usize };
    }
    obj
}
pub fn srgb_space() -> u64 {
    static S: OnceLock<u64> = OnceLock::new();
    *S.get_or_init(|| space("sRGB IEC61966-2.1", 1))
}
unsafe extern "C" fn sp_srgb(_: u64, _: u64) -> u64 { srgb_space() }
unsafe extern "C" fn sp_p3(_: u64, _: u64) -> u64 {
    static S: OnceLock<u64> = OnceLock::new();
    *S.get_or_init(|| space("Display P3", 1))
}
unsafe extern "C" fn sp_gray(_: u64, _: u64) -> u64 {
    static S: OnceLock<u64> = OnceLock::new();
    *S.get_or_init(|| space("Generic Gray", 0))
}
unsafe extern "C" fn sp_init_cg(this: u64, _: u64, cgs: u64) -> u64 {
    if let Some(s) = st::<SpaceState>(this) {
        if cgs != 0 {
            cf::retain(cgs as cf::CFTypeRef);
        }
        s.cg = cgs as usize;
        s.model = 1;
        s.name = "Custom";
    }
    this
}
unsafe extern "C" fn sp_cg(this: u64, _: u64) -> u64 { st::<SpaceState>(this).map(|s| s.cg as u64).unwrap_or(0) }
unsafe extern "C" fn sp_model(this: u64, _: u64) -> i64 { st::<SpaceState>(this).map(|s| s.model).unwrap_or(1) }
unsafe extern "C" fn sp_ncomp(this: u64, _: u64) -> i64 { if st::<SpaceState>(this).map(|s| s.model).unwrap_or(1) == 0 { 1 } else { 3 } }
unsafe extern "C" fn sp_name(this: u64, _: u64) -> u64 { ns(st::<SpaceState>(this).map(|s| s.name).unwrap_or("sRGB")) }
unsafe extern "C" fn sp_list(_: u64, _: u64, _: i64) -> u64 { array_of(&[srgb_space()]) }

// ---------------------------------------------------------------------------
// NSBezierPath

#[derive(Default)]
pub struct PathState {
    path: usize,
    width: f64,
    cap: i32,
    join: i32,
    miter: f64,
    winding: i64,
    dash: Vec<f64>,
    dash_phase: f64,
}

static DEFAULT_WIDTH: std::sync::Mutex<f64> = std::sync::Mutex::new(1.0);

fn ps(obj: u64) -> Option<&'static mut PathState> {
    let s = st_of::<PathState>(obj, "NSBezierPath")?;
    if s.path == 0 {
        s.path = unsafe { cgpath::CGPathCreateMutable() } as usize;
        s.width = *DEFAULT_WIDTH.lock().unwrap_or_else(|e| e.into_inner());
        s.miter = 10.0;
    }
    Some(s)
}
fn cgp(obj: u64) -> cf::CFTypeRef {
    ps(obj).map(|s| s.path as cf::CFTypeRef).unwrap_or(std::ptr::null())
}
fn new_path(cls: u64) -> u64 {
    let c = if cls != 0 { cls } else { class("NSBezierPath") };
    let o = unsafe { objc::msg_send(c, "alloc", &[]) };
    let o = unsafe { objc::msg_send(o, "init", &[]) };
    let _ = ps(o);
    objc::push_autorelease(o)
}
pub fn path_cg(obj: u64) -> cf::CFTypeRef {
    cgp(obj)
}
unsafe extern "C" fn p_new(cls: u64, _: u64) -> u64 { new_path(cls) }
unsafe extern "C" fn p_rect(cls: u64, _: u64, r: NSRect) -> u64 {
    let o = new_path(cls);
    unsafe { cgpath::CGPathAddRect(cgp(o), std::ptr::null(), r) };
    o
}
unsafe extern "C" fn p_oval(cls: u64, _: u64, r: NSRect) -> u64 {
    let o = new_path(cls);
    unsafe { cgpath::CGPathAddEllipseInRect(cgp(o), std::ptr::null(), r) };
    o
}
unsafe extern "C" fn p_round(cls: u64, _: u64, r: NSRect, rx: f64, ry: f64) -> u64 {
    let o = new_path(cls);
    add_round(cgp(o), r, rx, ry);
    o
}
fn add_round(p: cf::CFTypeRef, r: NSRect, rx: f64, ry: f64) {
    let rx = rx.min(r.size.width / 2.0).max(0.0);
    let ry = ry.min(r.size.height / 2.0).max(0.0);
    if rx <= 0.0 || ry <= 0.0 {
        unsafe { cgpath::CGPathAddRect(p, std::ptr::null(), r) };
    } else {
        unsafe { cgpath::CGPathAddRoundedRect(p, std::ptr::null(), r, rx, ry) };
    }
}
pub fn fill_rect(r: NSRect) {
    let ctx = current_cg();
    if !ctx.is_null() {
        unsafe { cg::CGContextFillRect(ctx, r) };
    }
}
unsafe extern "C" fn p_fill_rect(_: u64, _: u64, r: NSRect) { fill_rect(r); }
unsafe extern "C" fn p_stroke_rect(_: u64, _: u64, r: NSRect) {
    let ctx = current_cg();
    if !ctx.is_null() {
        unsafe { cg::CGContextStrokeRect(ctx, r) };
    }
}
unsafe extern "C" fn p_clip_rect(_: u64, _: u64, r: NSRect) {
    let ctx = current_cg();
    if !ctx.is_null() {
        unsafe { cg::CGContextClipToRect(ctx, r) };
    }
}
unsafe extern "C" fn p_stroke_line(_: u64, _: u64, a: NSPoint, b: NSPoint) {
    let ctx = current_cg();
    if ctx.is_null() {
        return;
    }
    let w = *DEFAULT_WIDTH.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        cg::CGContextBeginPath(ctx);
        cg::CGContextMoveToPoint(ctx, a.x, a.y);
        cg::CGContextAddLineToPoint(ctx, b.x, b.y);
        cg::CGContextSetLineWidth(ctx, w);
        cg::CGContextStrokePath(ctx);
    }
}
unsafe extern "C" fn p_set_default_width(_: u64, _: u64, w: f64) {
    *DEFAULT_WIDTH.lock().unwrap_or_else(|e| e.into_inner()) = w;
}
unsafe extern "C" fn p_default_width(_: u64, _: u64) -> f64 { *DEFAULT_WIDTH.lock().unwrap_or_else(|e| e.into_inner()) }
unsafe extern "C" fn p_move(this: u64, _: u64, p: NSPoint) { unsafe { cgpath::CGPathMoveToPoint(cgp(this), std::ptr::null(), p.x, p.y) } }
unsafe extern "C" fn p_line(this: u64, _: u64, p: NSPoint) { unsafe { cgpath::CGPathAddLineToPoint(cgp(this), std::ptr::null(), p.x, p.y) } }
unsafe extern "C" fn p_rel_move(this: u64, _: u64, p: NSPoint) {
    let c = unsafe { cgpath::CGPathGetCurrentPoint(cgp(this)) };
    unsafe { cgpath::CGPathMoveToPoint(cgp(this), std::ptr::null(), c.x + p.x, c.y + p.y) }
}
unsafe extern "C" fn p_rel_line(this: u64, _: u64, p: NSPoint) {
    let c = unsafe { cgpath::CGPathGetCurrentPoint(cgp(this)) };
    unsafe { cgpath::CGPathAddLineToPoint(cgp(this), std::ptr::null(), c.x + p.x, c.y + p.y) }
}
unsafe extern "C" fn p_curve(this: u64, _: u64, p: NSPoint, c1: NSPoint, c2: NSPoint) {
    unsafe { cgpath::CGPathAddCurveToPoint(cgp(this), std::ptr::null(), c1.x, c1.y, c2.x, c2.y, p.x, p.y) }
}
unsafe extern "C" fn p_close(this: u64, _: u64) { unsafe { cgpath::CGPathCloseSubpath(cgp(this)) } }
unsafe extern "C" fn p_append(this: u64, _: u64, other: u64) {
    let o = cgp(other);
    if !o.is_null() {
        unsafe { cgpath::CGPathAddPath(cgp(this), std::ptr::null(), o) };
    }
}
unsafe extern "C" fn p_append_rect(this: u64, _: u64, r: NSRect) { unsafe { cgpath::CGPathAddRect(cgp(this), std::ptr::null(), r) } }
unsafe extern "C" fn p_append_oval(this: u64, _: u64, r: NSRect) { unsafe { cgpath::CGPathAddEllipseInRect(cgp(this), std::ptr::null(), r) } }
unsafe extern "C" fn p_append_round(this: u64, _: u64, r: NSRect, rx: f64, ry: f64) { add_round(cgp(this), r, rx, ry) }
unsafe extern "C" fn p_append_arc(this: u64, _: u64, c: NSPoint, r: f64, a0: f64, a1: f64, cw: u8) {
    unsafe { cgpath::CGPathAddArc(cgp(this), std::ptr::null(), c.x, c.y, r, a0.to_radians(), a1.to_radians(), cw != 0) }
}
unsafe extern "C" fn p_append_arc_ccw(this: u64, s: u64, c: NSPoint, r: f64, a0: f64, a1: f64) { unsafe { p_append_arc(this, s, c, r, a0, a1, 0) } }
unsafe extern "C" fn p_append_arc_from(this: u64, _: u64, a: NSPoint, b: NSPoint, r: f64) {
    unsafe { cgpath::CGPathAddArcToPoint(cgp(this), std::ptr::null(), a.x, a.y, b.x, b.y, r) }
}
unsafe extern "C" fn p_append_points(this: u64, _: u64, pts: *const NSPoint, n: i64) {
    if pts.is_null() || n <= 0 {
        return;
    }
    let pts = unsafe { std::slice::from_raw_parts(pts, n as usize) };
    let p = cgp(this);
    let empty = unsafe { cgpath::CGPathIsEmpty(p) };
    for (i, pt) in pts.iter().enumerate() {
        if i == 0 && empty {
            unsafe { cgpath::CGPathMoveToPoint(p, std::ptr::null(), pt.x, pt.y) };
        } else {
            unsafe { cgpath::CGPathAddLineToPoint(p, std::ptr::null(), pt.x, pt.y) };
        }
    }
}
unsafe extern "C" fn p_remove_all(this: u64, _: u64) {
    if let Some(s) = ps(this) {
        cf::release(s.path as cf::CFTypeRef);
        s.path = unsafe { cgpath::CGPathCreateMutable() } as usize;
    }
}
fn stroke_setup(ctx: cf::CFTypeRef, s: &PathState) {
    unsafe {
        cg::CGContextSetLineWidth(ctx, s.width);
        cg::CGContextSetLineCap(ctx, s.cap as u32);
        cg::CGContextSetLineJoin(ctx, s.join as u32);
        cg::CGContextSetMiterLimit(ctx, s.miter);
        if !s.dash.is_empty() {
            cg::CGContextSetLineDash(ctx, s.dash_phase, s.dash.as_ptr(), s.dash.len());
        }
    }
}
unsafe extern "C" fn p_fill(this: u64, _: u64) {
    let ctx = current_cg();
    let Some(s) = ps(this) else { return };
    if ctx.is_null() {
        return;
    }
    unsafe {
        cg::CGContextBeginPath(ctx);
        cg::CGContextAddPath(ctx, s.path as cf::CFTypeRef);
        if s.winding == 1 { cg::CGContextEOFillPath(ctx) } else { cg::CGContextFillPath(ctx) }
    }
}
unsafe extern "C" fn p_stroke(this: u64, _: u64) {
    let ctx = current_cg();
    let Some(s) = ps(this) else { return };
    if ctx.is_null() {
        return;
    }
    unsafe {
        cg::CGContextSaveGState(ctx);
        stroke_setup(ctx, s);
        cg::CGContextBeginPath(ctx);
        cg::CGContextAddPath(ctx, s.path as cf::CFTypeRef);
        cg::CGContextStrokePath(ctx);
        cg::CGContextRestoreGState(ctx);
    }
}
unsafe extern "C" fn p_add_clip(this: u64, _: u64) {
    let ctx = current_cg();
    let Some(s) = ps(this) else { return };
    if ctx.is_null() {
        return;
    }
    unsafe {
        cg::CGContextBeginPath(ctx);
        cg::CGContextAddPath(ctx, s.path as cf::CFTypeRef);
        if s.winding == 1 { cg::CGContextEOClip(ctx) } else { cg::CGContextClip(ctx) }
    }
}
unsafe extern "C" fn p_bounds(this: u64, _: u64) -> NSRect {
    let p = cgp(this);
    if p.is_null() || unsafe { cgpath::CGPathIsEmpty(p) } {
        return zero_rect();
    }
    unsafe { cgpath::CGPathGetPathBoundingBox(p) }
}
unsafe extern "C" fn p_cp_bounds(this: u64, _: u64) -> NSRect {
    let p = cgp(this);
    if p.is_null() || unsafe { cgpath::CGPathIsEmpty(p) } {
        return zero_rect();
    }
    unsafe { cgpath::CGPathGetBoundingBox(p) }
}
unsafe extern "C" fn p_current(this: u64, _: u64) -> NSPoint { unsafe { cgpath::CGPathGetCurrentPoint(cgp(this)) } }
unsafe extern "C" fn p_empty(this: u64, _: u64) -> u64 { yes(unsafe { cgpath::CGPathIsEmpty(cgp(this)) }) }
unsafe extern "C" fn p_contains(this: u64, _: u64, pt: NSPoint) -> u64 {
    let eo = ps(this).map(|s| s.winding == 1).unwrap_or(false);
    yes(unsafe { cgpath::CGPathContainsPoint(cgp(this), std::ptr::null(), pt, eo) })
}
unsafe extern "C" fn p_transform(this: u64, _: u64, xf: u64) {
    let t = xform_get(xf);
    if let Some(s) = ps(this) {
        let n = unsafe { cgpath::CGPathCreateCopyByTransformingPath(s.path as cf::CFTypeRef, &t) };
        if !n.is_null() {
            let m = unsafe { cgpath::CGPathCreateMutableCopy(n) };
            cf::release(n);
            cf::release(s.path as cf::CFTypeRef);
            s.path = m as usize;
        }
    }
}
unsafe extern "C" fn p_set_width(this: u64, _: u64, w: f64) {
    if let Some(s) = ps(this) {
        s.width = w;
    }
}
unsafe extern "C" fn p_width(this: u64, _: u64) -> f64 { ps(this).map(|s| s.width).unwrap_or(1.0) }
unsafe extern "C" fn p_set_cap(this: u64, _: u64, v: i64) {
    if let Some(s) = ps(this) {
        s.cap = v as i32;
    }
}
unsafe extern "C" fn p_cap(this: u64, _: u64) -> i64 { ps(this).map(|s| s.cap as i64).unwrap_or(0) }
unsafe extern "C" fn p_set_join(this: u64, _: u64, v: i64) {
    if let Some(s) = ps(this) {
        s.join = v as i32;
    }
}
unsafe extern "C" fn p_join(this: u64, _: u64) -> i64 { ps(this).map(|s| s.join as i64).unwrap_or(0) }
unsafe extern "C" fn p_set_miter(this: u64, _: u64, v: f64) {
    if let Some(s) = ps(this) {
        s.miter = v;
    }
}
unsafe extern "C" fn p_set_winding(this: u64, _: u64, v: i64) {
    if let Some(s) = ps(this) {
        s.winding = v;
    }
}
unsafe extern "C" fn p_winding(this: u64, _: u64) -> i64 { ps(this).map(|s| s.winding).unwrap_or(0) }
unsafe extern "C" fn p_set_dash(this: u64, _: u64, pat: *const f64, n: i64, phase: f64) {
    if let Some(s) = ps(this) {
        s.dash = if pat.is_null() || n <= 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(pat, n as usize) }.to_vec() };
        s.dash_phase = phase;
    }
}
unsafe extern "C" fn p_cgpath(this: u64, _: u64) -> u64 { cgp(this) as u64 }
unsafe extern "C" fn p_from_cgpath(cls: u64, _: u64, path: u64) -> u64 {
    let o = new_path(cls);
    if path != 0 {
        unsafe { cgpath::CGPathAddPath(cgp(o), std::ptr::null(), path as cf::CFTypeRef) };
    }
    o
}
unsafe extern "C" fn p_copy(this: u64, _: u64, _: u64) -> u64 {
    let o = unsafe { objc::msg_send(class("NSBezierPath"), "alloc", &[]) };
    let o = unsafe { objc::msg_send(o, "init", &[]) };
    let src = ps(this).map(|s| (s.path, s.width, s.cap, s.join, s.miter, s.winding, s.dash.clone(), s.dash_phase));
    if let (Some(d), Some((p, w, c, j, m, wi, da, dp))) = (ps(o), src) {
        cf::release(d.path as cf::CFTypeRef);
        d.path = unsafe { cgpath::CGPathCreateMutableCopy(p as cf::CFTypeRef) } as usize;
        d.width = w;
        d.cap = c;
        d.join = j;
        d.miter = m;
        d.winding = wi;
        d.dash = da;
        d.dash_phase = dp;
    }
    o
}
unsafe extern "C" fn p_dealloc(this: u64, sel: u64) {
    if let Some(s) = st_get::<PathState>(this) {
        if s.path != 0 {
            cf::release(s.path as cf::CFTypeRef);
        }
    }
    unsafe { slot_dealloc(this, sel) };
}

// ---------------------------------------------------------------------------
// NSAffineTransform

#[derive(Clone, Copy)]
struct Xf([f64; 6]);
impl Default for Xf {
    fn default() -> Self {
        Xf([1.0, 0.0, 0.0, 1.0, 0.0, 0.0])
    }
}
fn xs(obj: u64) -> Option<&'static mut Xf> {
    st_of::<Xf>(obj, "NSAffineTransform")
}
fn xform_get(obj: u64) -> CGAffineTransform {
    let x = xs(obj).map(|x| x.0).unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    CGAffineTransform { a: x[0], b: x[1], c: x[2], d: x[3], tx: x[4], ty: x[5] }
}
fn mul(m: [f64; 6], n: [f64; 6]) -> [f64; 6] {
    // m then n (row vector convention, like CGAffineTransformConcat(m, n)).
    [
        m[0] * n[0] + m[1] * n[2],
        m[0] * n[1] + m[1] * n[3],
        m[2] * n[0] + m[3] * n[2],
        m[2] * n[1] + m[3] * n[3],
        m[4] * n[0] + m[5] * n[2] + n[4],
        m[4] * n[1] + m[5] * n[3] + n[5],
    ]
}
fn prepend(this: u64, m: [f64; 6]) {
    if let Some(x) = xs(this) {
        x.0 = mul(m, x.0);
    }
}
unsafe extern "C" fn x_new(cls: u64, _: u64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "new", &[]) };
    let _ = xs(o);
    objc::push_autorelease(o)
}
unsafe extern "C" fn x_init_with(this: u64, _: u64, other: u64) -> u64 {
    let v = xs(other).map(|x| x.0).unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    if let Some(x) = xs(this) {
        x.0 = v;
    }
    this
}
unsafe extern "C" fn x_translate(this: u64, _: u64, dx: f64, dy: f64) { prepend(this, [1.0, 0.0, 0.0, 1.0, dx, dy]) }
unsafe extern "C" fn x_scale(this: u64, _: u64, s: f64) { prepend(this, [s, 0.0, 0.0, s, 0.0, 0.0]) }
unsafe extern "C" fn x_scale_xy(this: u64, _: u64, sx: f64, sy: f64) { prepend(this, [sx, 0.0, 0.0, sy, 0.0, 0.0]) }
unsafe extern "C" fn x_rotate_deg(this: u64, _: u64, d: f64) {
    let r = d.to_radians();
    prepend(this, [r.cos(), r.sin(), -r.sin(), r.cos(), 0.0, 0.0])
}
unsafe extern "C" fn x_rotate_rad(this: u64, s: u64, r: f64) { unsafe { x_rotate_deg(this, s, r.to_degrees()) } }
unsafe extern "C" fn x_invert(this: u64, _: u64) {
    if let Some(x) = xs(this) {
        let [a, b, c, d, tx, ty] = x.0;
        let det = a * d - b * c;
        if det.abs() > 1e-12 {
            x.0 = [d / det, -b / det, -c / det, a / det, (c * ty - d * tx) / det, (b * tx - a * ty) / det];
        }
    }
}
unsafe extern "C" fn x_append(this: u64, _: u64, other: u64) {
    let o = xs(other).map(|x| x.0).unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    if let Some(x) = xs(this) {
        x.0 = mul(x.0, o);
    }
}
unsafe extern "C" fn x_prepend(this: u64, _: u64, other: u64) {
    let o = xs(other).map(|x| x.0).unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    prepend(this, o);
}
unsafe extern "C" fn x_point(this: u64, _: u64, p: NSPoint) -> NSPoint {
    let [a, b, c, d, tx, ty] = xs(this).map(|x| x.0).unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    point(a * p.x + c * p.y + tx, b * p.x + d * p.y + ty)
}
unsafe extern "C" fn x_size(this: u64, _: u64, s: NSSize) -> NSSize {
    let [a, b, c, d, _, _] = xs(this).map(|x| x.0).unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    size(a * s.width + c * s.height, b * s.width + d * s.height)
}
#[repr(C)]
pub struct XfStruct {
    m: [f64; 6],
}
unsafe extern "C" fn x_struct(this: u64, _: u64) -> XfStruct { XfStruct { m: xs(this).map(|x| x.0).unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]) } }
unsafe extern "C" fn x_set_struct(this: u64, _: u64, s: XfStruct) {
    if let Some(x) = xs(this) {
        x.0 = s.m;
    }
}
unsafe extern "C" fn x_concat(this: u64, _: u64) {
    let ctx = current_cg();
    if !ctx.is_null() {
        unsafe { cg::CGContextConcatCTM(ctx, xform_get(this)) };
    }
}
unsafe extern "C" fn x_set(this: u64, _: u64) {
    let ctx = current_cg();
    if !ctx.is_null() {
        unsafe { cg::CGContextSetCTM(ctx, xform_get(this)) };
    }
}
unsafe extern "C" fn x_path(this: u64, _: u64, path: u64) -> u64 {
    let o = unsafe { p_copy(path, 0, 0) };
    unsafe { p_transform(o, 0, this) };
    objc::push_autorelease(o)
}
unsafe extern "C" fn x_copy(this: u64, _: u64, _: u64) -> u64 {
    let o = unsafe { objc::msg_send(class("NSAffineTransform"), "new", &[]) };
    unsafe { x_init_with(o, 0, this) }
}

// ---------------------------------------------------------------------------
// NSShadow

#[derive(Default)]
struct ShadowState {
    off: (f64, f64),
    blur: f64,
    color: u64,
}
unsafe extern "C" fn sh_set(this: u64, _: u64) {
    let Some(s) = st::<ShadowState>(this) else { return };
    let ctx = current_cg();
    if ctx.is_null() {
        return;
    }
    let col = if s.color != 0 { unsafe { i_cg(s.color, 0) } } else { 0 };
    unsafe { cg::CGContextSetShadowWithColor(ctx, size(s.off.0, s.off.1), s.blur, col as cf::CFTypeRef) };
}
unsafe extern "C" fn sh_set_off(this: u64, _: u64, o: NSSize) {
    if let Some(s) = st::<ShadowState>(this) {
        s.off = (o.width, o.height);
    }
}
unsafe extern "C" fn sh_off(this: u64, _: u64) -> NSSize { st::<ShadowState>(this).map(|s| size(s.off.0, s.off.1)).unwrap_or(size(0.0, 0.0)) }
unsafe extern "C" fn sh_set_blur(this: u64, _: u64, b: f64) {
    if let Some(s) = st::<ShadowState>(this) {
        s.blur = b;
    }
}
unsafe extern "C" fn sh_blur(this: u64, _: u64) -> f64 { st::<ShadowState>(this).map(|s| s.blur).unwrap_or(0.0) }
unsafe extern "C" fn sh_set_color(this: u64, _: u64, c: u64) {
    retain_obj(c);
    if let Some(s) = st::<ShadowState>(this) {
        s.color = c;
    }
}
unsafe extern "C" fn sh_color(this: u64, _: u64) -> u64 {
    let c = st::<ShadowState>(this).map(|s| s.color).unwrap_or(0);
    if c != 0 { c } else { make_auto(0.0, 0.0, 0.0, 1.0 / 3.0) }
}

// ---------------------------------------------------------------------------
// NSGradient

#[derive(Default)]
struct GradState {
    stops: Vec<([f64; 4], f64)>,
}
fn grad_init(this: u64, colors: &[u64], locs: Option<&[f64]>) -> u64 {
    let n = colors.len().max(1);
    if let Some(g) = st::<GradState>(this) {
        g.stops = colors
            .iter()
            .enumerate()
            .map(|(i, c)| (rgba_of(*c), locs.and_then(|l| l.get(i).copied()).unwrap_or(if n > 1 { i as f64 / (n - 1) as f64 } else { 0.0 })))
            .collect();
    }
    this
}
unsafe extern "C" fn gr_start_end(this: u64, _: u64, a: u64, b: u64) -> u64 { grad_init(this, &[a, b], None) }
unsafe extern "C" fn gr_colors(this: u64, _: u64, arr: u64) -> u64 {
    let n = unsafe { objc::msg_send(arr, "count", &[]) };
    let cols: Vec<u64> = (0..n).map(|i| unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) }).collect();
    grad_init(this, &cols, None)
}
unsafe extern "C" fn gr_colors_locs(this: u64, _: u64, arr: u64, locs: *const f64, _space: u64) -> u64 {
    let n = unsafe { objc::msg_send(arr, "count", &[]) };
    let cols: Vec<u64> = (0..n).map(|i| unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) }).collect();
    let l = if locs.is_null() { None } else { Some(unsafe { std::slice::from_raw_parts(locs, n as usize) }) };
    grad_init(this, &cols, l)
}
unsafe extern "C" fn gr_colors_and_locs(this: u64, _: u64, first: u64, mut args: ...) -> u64 {
    let mut cols = Vec::new();
    let mut locs = Vec::new();
    let mut cur = first;
    while cur != 0 && cols.len() < 64 {
        let loc: f64 = args.next_arg();
        cols.push(cur);
        locs.push(loc);
        cur = args.next_arg();
    }
    grad_init(this, &cols, Some(&locs))
}
fn cg_gradient(this: u64) -> cf::CFTypeRef {
    let stops = st::<GradState>(this).map(|g| g.stops.clone()).unwrap_or_default();
    let comps: Vec<f64> = stops.iter().flat_map(|(c, _)| c.iter().copied()).collect();
    let locs: Vec<f64> = stops.iter().map(|(_, l)| *l).collect();
    let space = unsafe { cgcolor::CGColorSpaceCreateDeviceRGB() };
    let g = unsafe { cg::CGGradientCreateWithColorComponents(space, comps.as_ptr(), locs.as_ptr(), locs.len()) };
    cf::release(space);
    g
}
fn draw_linear(this: u64, r: NSRect, angle: f64, clip: Option<u64>) {
    let ctx = current_cg();
    if ctx.is_null() {
        return;
    }
    let g = cg_gradient(this);
    if g.is_null() {
        return;
    }
    let rad = angle.to_radians();
    let (cx, cy) = (r.origin.x + r.size.width / 2.0, r.origin.y + r.size.height / 2.0);
    let half = (r.size.width * rad.cos().abs() + r.size.height * rad.sin().abs()) / 2.0;
    let start = point(cx - rad.cos() * half, cy - rad.sin() * half);
    let end = point(cx + rad.cos() * half, cy + rad.sin() * half);
    unsafe {
        cg::CGContextSaveGState(ctx);
        match clip {
            Some(p) => {
                cg::CGContextBeginPath(ctx);
                cg::CGContextAddPath(ctx, cgp(p));
                cg::CGContextClip(ctx);
            }
            None => cg::CGContextClipToRect(ctx, r),
        }
        cg::CGContextDrawLinearGradient(ctx, g, start, end, 3);
        cg::CGContextRestoreGState(ctx);
        cg::CGGradientRelease(g);
    }
}
unsafe extern "C" fn gr_draw_rect(this: u64, _: u64, r: NSRect, angle: f64) { draw_linear(this, r, angle, None) }
unsafe extern "C" fn gr_draw_path(this: u64, _: u64, p: u64, angle: f64) {
    let r = unsafe { p_bounds(p, 0) };
    draw_linear(this, r, angle, Some(p))
}
unsafe extern "C" fn gr_draw_points(this: u64, _: u64, a: NSPoint, b: NSPoint, opts: u64) {
    let ctx = current_cg();
    let g = cg_gradient(this);
    if ctx.is_null() || g.is_null() {
        return;
    }
    unsafe {
        cg::CGContextDrawLinearGradient(ctx, g, a, b, opts as u32);
        cg::CGGradientRelease(g);
    }
}
unsafe extern "C" fn gr_draw_radial(this: u64, _: u64, r: NSRect, _rel: NSPoint) {
    let ctx = current_cg();
    let g = cg_gradient(this);
    if ctx.is_null() || g.is_null() {
        return;
    }
    let c = point(r.origin.x + r.size.width / 2.0, r.origin.y + r.size.height / 2.0);
    unsafe {
        cg::CGContextSaveGState(ctx);
        cg::CGContextClipToRect(ctx, r);
        cg::CGContextDrawRadialGradient(ctx, g, c, 0.0, c, r.size.width.max(r.size.height) / 2.0, 3);
        cg::CGContextRestoreGState(ctx);
        cg::CGGradientRelease(g);
    }
}
unsafe extern "C" fn gr_count(this: u64, _: u64) -> i64 { st::<GradState>(this).map(|g| g.stops.len() as i64).unwrap_or(0) }
unsafe extern "C" fn gr_get(this: u64, _: u64, color: *mut u64, loc: *mut f64, i: i64) {
    let s = st::<GradState>(this).and_then(|g| g.stops.get(i as usize).copied());
    if let Some((c, l)) = s {
        if !color.is_null() {
            unsafe { *color = make_auto(c[0], c[1], c[2], c[3]) };
        }
        if !loc.is_null() {
            unsafe { *loc = l };
        }
    }
}
unsafe extern "C" fn gr_interp(this: u64, _: u64, at: f64) -> u64 {
    let stops = st::<GradState>(this).map(|g| g.stops.clone()).unwrap_or_default();
    if stops.is_empty() {
        return make_auto(0.0, 0.0, 0.0, 0.0);
    }
    let mut prev = stops[0];
    for s in &stops {
        if s.1 >= at {
            let span = (s.1 - prev.1).max(1e-9);
            let f = ((at - prev.1) / span).clamp(0.0, 1.0);
            let m = |i: usize| prev.0[i] + (s.0[i] - prev.0[i]) * f;
            return make_auto(m(0), m(1), m(2), m(3));
        }
        prev = *s;
    }
    let c = prev.0;
    make_auto(c[0], c[1], c[2], c[3])
}

// ---------------------------------------------------------------------------

pub fn register() {
    let _ = root("NSGraphicsContext")
        .meta("currentContext", g_current as *const (), "@@:")
        .meta("setCurrentContext:", g_set_current as *const (), "v@:@")
        .meta("graphicsContextWithCGContext:flipped:", g_with_cg as *const (), "@@:^vB")
        .meta("graphicsContextWithGraphicsPort:flipped:", g_with_cg as *const (), "@@:^vB")
        .meta("graphicsContextWithWindow:", g_with_window as *const (), "@@:@")
        .meta("graphicsContextWithBitmapImageRep:", g_with_rep as *const (), "@@:@")
        .meta("saveGraphicsState", g_save_class as *const (), "v@:")
        .meta("restoreGraphicsState", g_restore_class as *const (), "v@:")
        .meta("currentContextDrawingToScreen", ret_yes as *const (), "B@:")
        .inst("saveGraphicsState", g_save as *const (), "v@:")
        .inst("restoreGraphicsState", g_restore as *const (), "v@:")
        .inst("CGContext", g_cg as *const (), "^v@:")
        .inst("graphicsPort", g_cg as *const (), "^v@:")
        .inst("isFlipped", g_flipped as *const (), "B@:")
        .inst("isDrawingToScreen", ret_yes as *const (), "B@:")
        .inst("flushGraphics", nop as *const (), "v@:")
        .inst("setShouldAntialias:", g_set_aa as *const (), "v@:B")
        .inst("shouldAntialias", g_aa as *const (), "B@:")
        .inst("setImageInterpolation:", g_set_interp as *const (), "v@:Q")
        .inst("imageInterpolation", g_interp as *const (), "Q@:")
        .inst("setCompositingOperation:", g_set_op as *const (), "v@:Q")
        .inst("compositingOperation", g_op as *const (), "Q@:")
        .inst("setColorRenderingIntent:", nop1 as *const (), "v@:q")
        .inst("colorRenderingIntent", ret_zero as *const (), "q@:")
        .inst("attributes", ret_zero as *const (), "@@:")
        .inst("CIContext", ret_zero as *const (), "@@:")
        .inst("setPatternPhase:", nop as *const (), "v@:{CGPoint=dd}")
        .inst("dealloc", g_dealloc as *const (), "v@:");

    let color = root("NSColor")
        .meta("colorWithRed:green:blue:alpha:", c_rgba as *const (), "@@:dddd")
        .meta("colorWithSRGBRed:green:blue:alpha:", c_rgba as *const (), "@@:dddd")
        .meta("colorWithCalibratedRed:green:blue:alpha:", c_rgba as *const (), "@@:dddd")
        .meta("colorWithDeviceRed:green:blue:alpha:", c_rgba as *const (), "@@:dddd")
        .meta("colorWithDisplayP3Red:green:blue:alpha:", c_rgba as *const (), "@@:dddd")
        .meta("colorWithWhite:alpha:", c_white as *const (), "@@:dd")
        .meta("colorWithCalibratedWhite:alpha:", c_white as *const (), "@@:dd")
        .meta("colorWithDeviceWhite:alpha:", c_white as *const (), "@@:dd")
        .meta("colorWithGenericGamma22White:alpha:", c_white as *const (), "@@:dd")
        .meta("colorWithHue:saturation:brightness:alpha:", c_hsb as *const (), "@@:dddd")
        .meta("colorWithCalibratedHue:saturation:brightness:alpha:", c_hsb as *const (), "@@:dddd")
        .meta("colorWithDeviceHue:saturation:brightness:alpha:", c_hsb as *const (), "@@:dddd")
        .meta("colorWithCGColor:", c_cg as *const (), "@@:^v")
        .meta("colorWithColorSpace:components:count:", c_components as *const (), "@@:@^dq")
        .meta("colorWithPatternImage:", c_pattern as *const (), "@@:@")
        .meta("colorNamed:", c_named as *const (), "@@:@")
        .meta("colorNamed:bundle:", c_named_bundle as *const (), "@@:@@")
        .meta("colorWithName:dynamicProvider:", c_dynamic as *const (), "@@:@@?")
        .meta("colorWithCatalogName:colorName:", c_catalog as *const (), "@@:@@")
        .meta("alternatingContentBackgroundColors", c_alternating as *const (), "@@:")
        .meta("controlAlternatingRowBackgroundColors", c_alternating as *const (), "@@:")
        .meta("ignoresAlpha", c_ignores_alpha as *const (), "B@:")
        .meta("setIgnoresAlpha:", nop1 as *const (), "v@:B")
        .meta("currentControlTint", ret_zero as *const (), "Q@:")
        .inst("set", i_set as *const (), "v@:")
        .inst("setFill", i_set_fill as *const (), "v@:")
        .inst("setStroke", i_set_stroke as *const (), "v@:")
        .inst("colorWithAlphaComponent:", i_with_alpha as *const (), "@@:d")
        .inst("redComponent", i_r as *const (), "d@:")
        .inst("greenComponent", i_g as *const (), "d@:")
        .inst("blueComponent", i_b as *const (), "d@:")
        .inst("alphaComponent", i_a as *const (), "d@:")
        .inst("whiteComponent", i_w as *const (), "d@:")
        .inst("hueComponent", i_hue as *const (), "d@:")
        .inst("saturationComponent", i_sat as *const (), "d@:")
        .inst("brightnessComponent", i_bri as *const (), "d@:")
        .inst("getRed:green:blue:alpha:", i_get_rgba as *const (), "v@:^d^d^d^d")
        .inst("getWhite:alpha:", i_get_white as *const (), "v@:^d^d")
        .inst("getHue:saturation:brightness:alpha:", i_get_hsba as *const (), "v@:^d^d^d^d")
        .inst("getComponents:", i_get_components as *const (), "v@:^d")
        .inst("numberOfComponents", i_ncomp as *const (), "q@:")
        .inst("CGColor", i_cg as *const (), "^v@:")
        .inst("colorUsingColorSpace:", i_resolved as *const (), "@@:@")
        .inst("colorUsingColorSpaceName:", i_resolved as *const (), "@@:@")
        .inst("colorUsingColorSpaceName:device:", i_resolved as *const (), "@@:@@")
        .inst("colorUsingType:", i_resolved as *const (), "@@:q")
        .inst("colorSpace", i_space as *const (), "@@:")
        .inst("colorSpaceName", i_space_name as *const (), "@@:")
        .inst("type", i_type as *const (), "q@:")
        .inst("catalogNameComponent", i_catalog as *const (), "@@:")
        .inst("colorNameComponent", i_color_name as *const (), "@@:")
        .inst("localizedColorNameComponent", i_color_name as *const (), "@@:")
        .inst("patternImage", i_pattern as *const (), "@@:")
        .inst("blendedColorWithFraction:ofColor:", i_blend as *const (), "@@:d@")
        .inst("highlightWithLevel:", i_highlight as *const (), "@@:d")
        .inst("shadowWithLevel:", i_shadow as *const (), "@@:d")
        .inst("colorWithSystemEffect:", i_effect as *const (), "@@:q")
        .inst("isEqual:", i_is_equal as *const (), "B@:@")
        .inst("hash", i_hash as *const (), "Q@:")
        .inst("copyWithZone:", i_copy as *const (), "@@:^v")
        .inst("description", i_desc as *const (), "@@:")
        .inst("drawSwatchInRect:", i_swatch as *const (), "v@:{CGRect=dddd}")
        .inst("initWithCoder:", i_init_coder as *const (), "@@:@")
        .inst("encodeWithCoder:", nop1 as *const (), "v@:@")
        .inst("dealloc", i_dealloc as *const (), "v@:");
    for (sel, f) in SYSTEM_SELECTORS.iter().chain(FIXED_SELECTORS.iter()) {
        if sel.starts_with("alternatingContentBackground") {
            continue;
        }
        objc::add_method(color.cls, sel, *f as u64, "@@:", true);
    }

    let _ = root("NSColorSpace")
        .meta("sRGBColorSpace", sp_srgb as *const (), "@@:")
        .meta("genericRGBColorSpace", sp_srgb as *const (), "@@:")
        .meta("deviceRGBColorSpace", sp_srgb as *const (), "@@:")
        .meta("extendedSRGBColorSpace", sp_srgb as *const (), "@@:")
        .meta("adobeRGB1998ColorSpace", sp_srgb as *const (), "@@:")
        .meta("displayP3ColorSpace", sp_p3 as *const (), "@@:")
        .meta("extendedGenericGamma22GrayColorSpace", sp_gray as *const (), "@@:")
        .meta("genericGrayColorSpace", sp_gray as *const (), "@@:")
        .meta("deviceGrayColorSpace", sp_gray as *const (), "@@:")
        .meta("genericGamma22GrayColorSpace", sp_gray as *const (), "@@:")
        .meta("availableColorSpacesWithModel:", sp_list as *const (), "@@:q")
        .inst("initWithCGColorSpace:", sp_init_cg as *const (), "@@:^v")
        .inst("CGColorSpace", sp_cg as *const (), "^v@:")
        .inst("colorSpaceModel", sp_model as *const (), "q@:")
        .inst("numberOfColorComponents", sp_ncomp as *const (), "q@:")
        .inst("localizedName", sp_name as *const (), "@@:")
        .inst("ICCProfileData", ret_zero as *const (), "@@:");

    let _ = root("NSBezierPath")
        .meta("bezierPath", p_new as *const (), "@@:")
        .meta("bezierPathWithRect:", p_rect as *const (), "@@:{CGRect=dddd}")
        .meta("bezierPathWithOvalInRect:", p_oval as *const (), "@@:{CGRect=dddd}")
        .meta("bezierPathWithRoundedRect:xRadius:yRadius:", p_round as *const (), "@@:{CGRect=dddd}dd")
        .meta("bezierPathWithCGPath:", p_from_cgpath as *const (), "@@:^v")
        .meta("fillRect:", p_fill_rect as *const (), "v@:{CGRect=dddd}")
        .meta("strokeRect:", p_stroke_rect as *const (), "v@:{CGRect=dddd}")
        .meta("clipRect:", p_clip_rect as *const (), "v@:{CGRect=dddd}")
        .meta("strokeLineFromPoint:toPoint:", p_stroke_line as *const (), "v@:{CGPoint=dd}{CGPoint=dd}")
        .meta("setDefaultLineWidth:", p_set_default_width as *const (), "v@:d")
        .meta("defaultLineWidth", p_default_width as *const (), "d@:")
        .meta("setDefaultLineCapStyle:", nop1 as *const (), "v@:Q")
        .meta("setDefaultLineJoinStyle:", nop1 as *const (), "v@:Q")
        .meta("setDefaultMiterLimit:", nop as *const (), "v@:d")
        .meta("setDefaultFlatness:", nop as *const (), "v@:d")
        .meta("setDefaultWindingRule:", nop1 as *const (), "v@:Q")
        .inst("init", init_self as *const (), "@@:")
        .inst("moveToPoint:", p_move as *const (), "v@:{CGPoint=dd}")
        .inst("lineToPoint:", p_line as *const (), "v@:{CGPoint=dd}")
        .inst("relativeMoveToPoint:", p_rel_move as *const (), "v@:{CGPoint=dd}")
        .inst("relativeLineToPoint:", p_rel_line as *const (), "v@:{CGPoint=dd}")
        .inst("curveToPoint:controlPoint1:controlPoint2:", p_curve as *const (), "v@:{CGPoint=dd}{CGPoint=dd}{CGPoint=dd}")
        .inst("closePath", p_close as *const (), "v@:")
        .inst("appendBezierPath:", p_append as *const (), "v@:@")
        .inst("appendBezierPathWithRect:", p_append_rect as *const (), "v@:{CGRect=dddd}")
        .inst("appendBezierPathWithOvalInRect:", p_append_oval as *const (), "v@:{CGRect=dddd}")
        .inst("appendBezierPathWithRoundedRect:xRadius:yRadius:", p_append_round as *const (), "v@:{CGRect=dddd}dd")
        .inst("appendBezierPathWithArcWithCenter:radius:startAngle:endAngle:clockwise:", p_append_arc as *const (), "v@:{CGPoint=dd}dddB")
        .inst("appendBezierPathWithArcWithCenter:radius:startAngle:endAngle:", p_append_arc_ccw as *const (), "v@:{CGPoint=dd}ddd")
        .inst("appendBezierPathWithArcFromPoint:toPoint:radius:", p_append_arc_from as *const (), "v@:{CGPoint=dd}{CGPoint=dd}d")
        .inst("appendBezierPathWithPoints:count:", p_append_points as *const (), "v@:^{CGPoint=dd}q")
        .inst("removeAllPoints", p_remove_all as *const (), "v@:")
        .inst("fill", p_fill as *const (), "v@:")
        .inst("stroke", p_stroke as *const (), "v@:")
        .inst("addClip", p_add_clip as *const (), "v@:")
        .inst("setClip", p_add_clip as *const (), "v@:")
        .inst("bounds", p_bounds as *const (), "{CGRect=dddd}@:")
        .inst("controlPointBounds", p_cp_bounds as *const (), "{CGRect=dddd}@:")
        .inst("currentPoint", p_current as *const (), "{CGPoint=dd}@:")
        .inst("isEmpty", p_empty as *const (), "B@:")
        .inst("containsPoint:", p_contains as *const (), "B@:{CGPoint=dd}")
        .inst("transformUsingAffineTransform:", p_transform as *const (), "v@:@")
        .inst("setLineWidth:", p_set_width as *const (), "v@:d")
        .inst("lineWidth", p_width as *const (), "d@:")
        .inst("setLineCapStyle:", p_set_cap as *const (), "v@:Q")
        .inst("lineCapStyle", p_cap as *const (), "Q@:")
        .inst("setLineJoinStyle:", p_set_join as *const (), "v@:Q")
        .inst("lineJoinStyle", p_join as *const (), "Q@:")
        .inst("setMiterLimit:", p_set_miter as *const (), "v@:d")
        .inst("setFlatness:", nop as *const (), "v@:d")
        .inst("setWindingRule:", p_set_winding as *const (), "v@:Q")
        .inst("windingRule", p_winding as *const (), "Q@:")
        .inst("setLineDash:count:phase:", p_set_dash as *const (), "v@:^dqd")
        .inst("CGPath", p_cgpath as *const (), "^v@:")
        .inst("copyWithZone:", p_copy as *const (), "@@:^v")
        .inst("bezierPathByFlatteningPath", p_copy as *const (), "@@:")
        .inst("bezierPathByReversingPath", p_copy as *const (), "@@:")
        .inst("dealloc", p_dealloc as *const (), "v@:");

    let _ = root("NSAffineTransform")
        .meta("transform", x_new as *const (), "@@:")
        .inst("init", init_self as *const (), "@@:")
        .inst("initWithTransform:", x_init_with as *const (), "@@:@")
        .inst("translateXBy:yBy:", x_translate as *const (), "v@:dd")
        .inst("scaleBy:", x_scale as *const (), "v@:d")
        .inst("scaleXBy:yBy:", x_scale_xy as *const (), "v@:dd")
        .inst("rotateByDegrees:", x_rotate_deg as *const (), "v@:d")
        .inst("rotateByRadians:", x_rotate_rad as *const (), "v@:d")
        .inst("invert", x_invert as *const (), "v@:")
        .inst("appendTransform:", x_append as *const (), "v@:@")
        .inst("prependTransform:", x_prepend as *const (), "v@:@")
        .inst("transformPoint:", x_point as *const (), "{CGPoint=dd}@:{CGPoint=dd}")
        .inst("transformSize:", x_size as *const (), "{CGSize=dd}@:{CGSize=dd}")
        .inst("transformStruct", x_struct as *const (), "{NSAffineTransformStruct=dddddd}@:")
        .inst("setTransformStruct:", x_set_struct as *const (), "v@:{NSAffineTransformStruct=dddddd}")
        .inst("transformBezierPath:", x_path as *const (), "@@:@")
        .inst("concat", x_concat as *const (), "v@:")
        .inst("set", x_set as *const (), "v@:")
        .inst("copyWithZone:", x_copy as *const (), "@@:^v");

    let _ = root("NSShadow")
        .inst("init", init_self as *const (), "@@:")
        .inst("set", sh_set as *const (), "v@:")
        .inst("setShadowOffset:", sh_set_off as *const (), "v@:{CGSize=dd}")
        .inst("shadowOffset", sh_off as *const (), "{CGSize=dd}@:")
        .inst("setShadowBlurRadius:", sh_set_blur as *const (), "v@:d")
        .inst("shadowBlurRadius", sh_blur as *const (), "d@:")
        .inst("setShadowColor:", sh_set_color as *const (), "v@:@")
        .inst("shadowColor", sh_color as *const (), "@@:");

    let _ = root("NSGradient")
        .inst("initWithStartingColor:endingColor:", gr_start_end as *const (), "@@:@@")
        .inst("initWithColors:", gr_colors as *const (), "@@:@")
        .inst("initWithColorsAndLocations:", gr_colors_and_locs as *const (), "@@:@")
        .inst("initWithColors:atLocations:colorSpace:", gr_colors_locs as *const (), "@@:@^d@")
        .inst("drawInRect:angle:", gr_draw_rect as *const (), "v@:{CGRect=dddd}d")
        .inst("drawInBezierPath:angle:", gr_draw_path as *const (), "v@:@d")
        .inst("drawFromPoint:toPoint:options:", gr_draw_points as *const (), "v@:{CGPoint=dd}{CGPoint=dd}Q")
        .inst("drawInRect:relativeCenterPosition:", gr_draw_radial as *const (), "v@:{CGRect=dddd}{CGPoint=dd}")
        .inst("numberOfColorStops", gr_count as *const (), "q@:")
        .inst("getColor:location:atIndex:", gr_get as *const (), "v@:^@^dq")
        .inst("interpolatedColorAtLocation:", gr_interp as *const (), "@@:d")
        .inst("colorSpace", i_space as *const (), "@@:");
}
