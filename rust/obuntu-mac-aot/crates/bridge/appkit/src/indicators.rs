//! Views that show an amount or set things apart: `NSProgressIndicator`, `NSSlider`,
//! `NSStepper`, `NSSwitch` and `NSBox`.

use crate::controls::{line_height, view};
use crate::drawing::{colour, context};
use crate::state::store;
use crate::views::{convert_point, make_view_with_frame, mark_window_of_view_dirty, set_view_frame, view_add_subview, view_bounds_rect};
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_bridge_cg::{CGContext, CGPoint, CGRect, CGSize, CTFont, CTLine};

fn semantic(name: &str) -> [f32; 4] {
    colour(send(class("NSColor"), name, &[]))
}
fn number(o: Id, message: &str) -> usize {
    send(o, message, &[]) as usize
}
fn real(o: Id, key: &'static str, usual: f64) -> f64 {
    f64::from_bits(props::load_or(o, key, usual.to_bits()))
}
fn set_real(o: Id, key: &'static str, v: f64) {
    props::store(o, key, Kind::Real, v.to_bits());
    mark_window_of_view_dirty(o as usize);
}
fn fill(c: &mut CGContext, r: CGRect, radius: f64, color: [f32; 4]) {
    c.gstate.fill_color = color;
    c.fill_rounded_rect(r, radius);
}
fn faded(c: [f32; 4], by: f32) -> [f32; 4] {
    [c[0], c[1], c[2], c[3] * by]
}
/// How far along a value is, from 0 to 1.
fn part(o: Id) -> f64 {
    let (low, high) = (real(o, "minValue", 0.0), real(o, "maxValue", most(o)));
    if high > low { ((real(o, "doubleValue", 0.0) - low) / (high - low)).clamp(0.0, 1.0) } else { 0.0 }
}
/// What a range goes to when nothing was said.
fn most(o: Id) -> f64 {
    if is_a(o, "NSSlider") { 1.0 } else { 100.0 }
}
/// Where the pointer is, in the view's coordinates.
pub(crate) fn pointer(o: Id, event: Id) -> CGPoint {
    use obuntu_abi_objc::{runtime::{class_getMethodImplementation, object_getClass}, selector::intern_sel};
    let sel = intern_sel("locationInWindow");
    let f = class_getMethodImplementation(object_getClass(event), sel) as usize;
    let (x, y) = if f == 0 { (0.0, 0.0) } else { obuntu_abi_darwin::guest_call::call_c_for_pair(f, &[event as u64, sel as u64], &[]) };
    convert_point(CGPoint { x, y }, 0, o as usize)
}
extern "C-unwind" fn yes(_: Id, _: Sel) -> bool {
    true
}
fn act(o: Id) {
    if let Some(v) = view(o) {
        crate::bindings::act(o, v.action_sel, v.target);
    }
}

// ---------------------------------------------------------------- Values

extern "C-unwind" fn value(this: Id, _: Sel) -> f64 {
    real(this, "doubleValue", 0.0)
}
/// A value outside of the range counts as its nearest end.
fn set(this: Id, v: f64) {
    let (low, high) = (real(this, "minValue", 0.0), real(this, "maxValue", most(this)));
    set_real(this, "doubleValue", if is_a(this, "NSProgressIndicator") { v } else { v.max(low).min(high.max(low)) });
}
extern "C-unwind" fn set_value(this: Id, _: Sel, v: f64) {
    set(this, v);
}
extern "C-unwind" fn float_value(this: Id, _: Sel) -> f32 {
    real(this, "doubleValue", 0.0) as f32
}
extern "C-unwind" fn set_float_value(this: Id, _: Sel, v: f32) {
    set(this, v as f64);
}
extern "C-unwind" fn integer_value(this: Id, _: Sel) -> isize {
    real(this, "doubleValue", 0.0) as isize
}
extern "C-unwind" fn set_integer_value(this: Id, _: Sel, v: isize) {
    set(this, v as f64);
}
extern "C-unwind" fn set_int_value(this: Id, _: Sel, v: i32) {
    set(this, v as f64);
}
extern "C-unwind" fn string_value(this: Id, _: Sel) -> Id {
    text(&real(this, "doubleValue", 0.0).to_string())
}
extern "C-unwind" fn least(this: Id, _: Sel) -> f64 {
    real(this, "minValue", 0.0)
}
extern "C-unwind" fn set_least(this: Id, _: Sel, v: f64) {
    set_real(this, "minValue", v);
}
extern "C-unwind" fn largest(this: Id, _: Sel) -> f64 {
    real(this, "maxValue", most(this))
}
extern "C-unwind" fn set_largest(this: Id, _: Sel, v: f64) {
    set_real(this, "maxValue", v);
}
fn give_values(c: Id) {
    replace(c, &[
        ("doubleValue", value as P),
        ("setDoubleValue:", set_value as P),
        ("floatValue", float_value as P),
        ("setFloatValue:", set_float_value as P),
        ("integerValue", integer_value as P),
        ("setIntegerValue:", set_integer_value as P),
        ("intValue", integer_value as P),
        ("setIntValue:", set_int_value as P),
        ("stringValue", string_value as P),
        ("minValue", least as P),
        ("setMinValue:", set_least as P),
        ("maxValue", largest as P),
        ("setMaxValue:", set_largest as P),
    ]);
}
fn replace(c: Id, list: &[(&str, P)]) {
    list.iter().for_each(|&(s, f)| obuntu_abi_foundation::payload::override_method(c as *mut _, s, f));
}

// ---------------------------------------------------------------- NSProgressIndicator

const SPINNING: usize = 1;
const SMALL: usize = 1;
const TURNS: f64 = 1.0;
fn is_turning(this: Id) -> bool {
    props::load(this, "turning") != 0
}
fn seconds() -> f64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()
}
extern "C-unwind" fn pi_draw(this: Id, _: Sel, _dirty: CGRect) {
    let Some(c) = context() else { return };
    let b = view_bounds_rect(this as usize);
    let (w, h) = (b.size.width, b.size.height);
    let (turning, endless) = (is_turning(this), number(this, "isIndeterminate") & 0xff != 0);
    if !turning && endless && number(this, "isDisplayedWhenStopped") & 0xff == 0 {
        return;
    }
    if number(this, "style") == SPINNING {
        let (cx, cy, r) = (w * 0.5, h * 0.5, w.min(h) * 0.5);
        let ink = semantic("labelColor");
        if !endless {
            // A disc that fills up like a clock.
            fill(c, CGRect::new(cx - r + 1.0, cy - r + 1.0, 2.0 * r - 2.0, 2.0 * r - 2.0), r, faded(ink, 0.15));
            let end = part(this) * std::f64::consts::TAU;
            c.begin_path();
            c.move_to(cx, cy);
            for i in 0..=64 {
                let a = end * i as f64 / 64.0 - std::f64::consts::FRAC_PI_2;
                c.add_line_to(cx + a.cos() * (r - 1.0), cy + a.sin() * (r - 1.0));
            }
            c.close_path();
            c.gstate.fill_color = semantic("controlAccentColor");
            return c.fill_path();
        }
        const SPOKES: usize = 8;
        let ahead = if turning { (seconds() * TURNS).fract() * SPOKES as f64 } else { 0.0 } as usize;
        for i in 0..SPOKES {
            let age = (ahead + SPOKES - i) % SPOKES;
            let strength = 0.75 - 0.6 * age as f32 / SPOKES as f32;
            c.save_gstate();
            c.translate_ctm(cx, cy);
            c.rotate_ctm(std::f64::consts::TAU * i as f64 / SPOKES as f64);
            let (thick, inner, outer) = (r * 0.2, r * 0.42, r * 0.92);
            c.gstate.fill_color = faded(ink, strength);
            rounded_path(c, CGRect::new(-thick * 0.5, -outer, thick, outer - inner), thick * 0.5);
            c.restore_gstate();
        }
        return;
    }
    let thick = if number(this, "controlSize") == SMALL { 4.0 } else { 6.0 };
    let track = CGRect::new(0.0, (h - thick) * 0.5, w, thick);
    fill(c, track, thick * 0.5, faded(semantic("labelColor"), 0.12));
    let accent = semantic("controlAccentColor");
    if endless {
        let long = w * 0.3;
        let at = if turning { (seconds() * 0.6).fract() * (w + long) - long } else { 0.0 };
        let (from, to) = (at.max(0.0), (at + long).min(w));
        if to - from > 1.0 {
            fill(c, CGRect::new(from, track.origin.y, to - from, thick), thick * 0.5, accent);
        }
    } else if part(this) > 0.0 {
        fill(c, CGRect::new(0.0, track.origin.y, (w * part(this)).max(thick), thick), thick * 0.5, accent);
    }
}
/// `fill_rounded_rect` works along the axes; a path follows a turned context.
fn rounded_path(c: &mut CGContext, r: CGRect, radius: f64) {
    let (x, y, w, h) = (r.origin.x, r.origin.y, r.size.width, r.size.height);
    c.begin_path();
    for (i, (cx, cy)) in [(x + w - radius, y + radius), (x + w - radius, y + h - radius), (x + radius, y + h - radius), (x + radius, y + radius)].into_iter().enumerate() {
        for s in 0..=6 {
            let a = (i as f64 - 1.0 + s as f64 / 6.0) * std::f64::consts::FRAC_PI_2;
            let (px, py) = (cx + a.cos() * radius, cy + a.sin() * radius);
            if i == 0 && s == 0 { c.move_to(px, py) } else { c.add_line_to(px, py) }
        }
    }
    c.close_path();
    c.fill_path();
}
extern "C-unwind" fn pi_size(this: Id, _: Sel) -> CGSize {
    if number(this, "style") != SPINNING {
        return CGSize { width: -1.0, height: if number(this, "controlSize") == SMALL { 12.0 } else { 20.0 } };
    }
    let side = if number(this, "controlSize") == SMALL { 16.0 } else { 32.0 };
    CGSize { width: side, height: side }
}
extern "C-unwind" fn pi_fit(this: Id, s: Sel) {
    let (Some(v), size) = (view(this), pi_size(this, s)) else { return };
    let width = if size.width < 0.0 { v.frame.size.width } else { size.width };
    set_view_frame(this, CGRect { origin: v.frame.origin, size: CGSize { width, height: size.height } });
}
extern "C-unwind" fn pi_start(this: Id, _: Sel, _: Id) {
    if is_turning(this) {
        return;
    }
    props::store(this, "turning", Kind::Int, 1);
    mark_window_of_view_dirty(this as usize);
    turn_again();
}
extern "C-unwind" fn pi_stop(this: Id, _: Sel, _: Id) {
    props::store(this, "turning", Kind::Int, 0);
    mark_window_of_view_dirty(this as usize);
}
/// Draws the turning ones on the screen again and again, until none is left.
fn turn_again() {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, SeqCst) {
        return;
    }
    extern "C" fn step(_: Id) {
        BUSY.store(false, SeqCst);
        let all: Vec<usize> = store().lock().unwrap().views.iter().filter(|(_, v)| v.window != 0 && !v.hidden).map(|(&v, _)| v).collect();
        let mut some = false;
        for v in all.into_iter().filter(|&v| is_a(v as Id, "NSProgressIndicator") && is_turning(v as Id)) {
            some = true;
            let endless = number(v as Id, "isIndeterminate") & 0xff != 0;
            let window = send(v as Id, "window", &[]);
            if endless && asks(window, "isVisible", &[]) && !asks(v as Id, "isHiddenOrHasHiddenAncestor", &[]) {
                mark_window_of_view_dirty(v);
            }
        }
        if some {
            turn_again();
        }
    }
    const EVERY: i64 = 50_000_000;
    use obuntu_abi_darwin::sync::{dispatch_after_f, dispatch_get_main_queue, dispatch_time};
    dispatch_after_f(dispatch_time(0, EVERY), dispatch_get_main_queue(), NIL, step);
}
extern "C-unwind" fn pi_add(this: Id, _: Sel, by: f64) {
    set(this, real(this, "doubleValue", 0.0) + by);
}
extern "C-unwind" fn pi_set_endless(this: Id, _: Sel, on: bool) {
    props::store(this, "indeterminate", Kind::Int, on as u64);
    mark_window_of_view_dirty(this as usize);
}
extern "C-unwind" fn pi_endless(this: Id, _: Sel) -> bool {
    props::load_or(this, "indeterminate", 1) != 0
}

// ---------------------------------------------------------------- NSSlider

const KNOB: f64 = 16.0;
fn is_upright(this: Id) -> bool {
    let b = view_bounds_rect(this as usize);
    props::load_or(this, "vertical", (b.size.height > b.size.width) as u64) != 0
}
extern "C-unwind" fn sl_upright(this: Id, _: Sel) -> bool {
    is_upright(this)
}
extern "C-unwind" fn sl_set_upright(this: Id, _: Sel, on: bool) {
    props::store(this, "vertical", Kind::Int, on as u64);
    mark_window_of_view_dirty(this as usize);
}
extern "C-unwind" fn sl_draw(this: Id, _: Sel, _dirty: CGRect) {
    let Some(c) = context() else { return };
    let b = view_bounds_rect(this as usize);
    let (w, h, upright) = (b.size.width, b.size.height, is_upright(this));
    let live = view(this).is_some_and(|v| v.enabled);
    let dim = |c: [f32; 4]| if live { c } else { faded(c, 0.4) };
    let (long, across) = if upright { (h, w) } else { (w, h) };
    const THICK: f64 = 4.0;
    // Along the slider, and across it; one that stands counts from its foot.
    let place = |from: f64, to: f64, thick: f64| if upright { CGRect::new((across - thick) * 0.5, long - to, thick, to - from) } else { CGRect::new(from, (across - thick) * 0.5, to - from, thick) };
    let at = KNOB * 0.5 + part(this) * (long - KNOB).max(0.0);
    fill(c, place(0.0, long, THICK), THICK * 0.5, dim(faded(semantic("labelColor"), 0.15)));
    let ticks = number(this, "numberOfTickMarks");
    for i in 0..ticks {
        let t = KNOB * 0.5 + (long - KNOB) * if ticks > 1 { i as f64 / (ticks - 1) as f64 } else { 0.5 };
        fill(c, place(t - 0.75, t + 0.75, 8.0), 0.75, dim(semantic("tertiaryLabelColor")));
    }
    let tint = send(this, "trackFillColor", &[]);
    fill(c, place(0.0, at, THICK), THICK * 0.5, dim(if tint.is_null() { semantic("controlAccentColor") } else { colour(tint) }));
    let knob = place(at - KNOB * 0.5, at + KNOB * 0.5, KNOB);
    fill(c, CGRect::new(knob.origin.x - 0.5, knob.origin.y - 0.5, KNOB + 1.0, KNOB + 1.0), KNOB * 0.5 + 0.5, [0.0, 0.0, 0.0, 0.25]);
    fill(c, knob, KNOB * 0.5, if live { [1.0; 4] } else { [0.8, 0.8, 0.8, 1.0] });
}
fn follow(this: Id, event: Id) {
    let b = view_bounds_rect(this as usize);
    let p = pointer(this, event);
    let along = if is_upright(this) { ((b.size.height - p.y) - KNOB * 0.5) / (b.size.height - KNOB) } else { (p.x - KNOB * 0.5) / (b.size.width - KNOB) };
    let mut at = along.clamp(0.0, 1.0);
    let ticks = number(this, "numberOfTickMarks");
    if ticks > 1 && number(this, "allowsTickMarkValuesOnly") & 0xff != 0 {
        at = (at * (ticks - 1) as f64).round() / (ticks - 1) as f64;
    }
    let (low, high) = (real(this, "minValue", 0.0), real(this, "maxValue", most(this)));
    set(this, low + at * (high - low));
}
extern "C-unwind" fn sl_down(this: Id, _: Sel, event: Id) {
    if view(this).is_some_and(|v| v.enabled) {
        follow(this, event);
        if number(this, "isContinuous") & 0xff != 0 {
            act(this);
        }
    }
}
extern "C-unwind" fn sl_up(this: Id, _: Sel, event: Id) {
    if view(this).is_some_and(|v| v.enabled) {
        let before = real(this, "doubleValue", 0.0);
        follow(this, event);
        if number(this, "isContinuous") & 0xff == 0 || real(this, "doubleValue", 0.0) != before {
            act(this);
        }
    }
}
extern "C-unwind" fn sl_size(this: Id, _: Sel) -> CGSize {
    let across = if number(this, "numberOfTickMarks") > 0 { KNOB + 8.0 } else { KNOB };
    if is_upright(this) { CGSize { width: across, height: -1.0 } } else { CGSize { width: -1.0, height: across } }
}
extern "C-unwind" fn sl_with_range(c: Id, _: Sel, v: f64, low: f64, high: f64, target: Id, action: Sel) -> Id {
    let s = sl_with(c, std::ptr::null(), target, action);
    set_real(s, "minValue", low);
    set_real(s, "maxValue", high);
    set(s, v);
    s
}
extern "C-unwind" fn sl_with(c: Id, _: Sel, target: Id, action: Sel) -> Id {
    let s = send(send(c, "alloc", &[]), "init", &[]);
    set_view_frame(s, CGRect::new(0.0, 0.0, 100.0, KNOB));
    send(s, "setTarget:", &[target as usize]);
    send(s, "setAction:", &[action as usize]);
    objc_autorelease(s)
}

// ---------------------------------------------------------------- NSStepper

extern "C-unwind" fn st_draw(this: Id, _: Sel, _dirty: CGRect) {
    let (Some(c), Some(v)) = (context(), view(this)) else { return };
    let b = view_bounds_rect(this as usize);
    let (w, h) = (b.size.width, b.size.height);
    fill(c, b, 5.0, semantic("controlColor"));
    let ink = faded(semantic("labelColor"), if v.enabled { 0.85 } else { 0.35 });
    fill(c, CGRect::new(2.0, h * 0.5 - 0.5, w - 4.0, 1.0), 0.0, semantic("separatorColor"));
    let pressed = props::load(this, "pressed");
    for (i, up) in [(1, 1.0), (2, -1.0)] {
        let cy = h * if up > 0.0 { 0.27 } else { 0.73 };
        if pressed == i {
            fill(c, CGRect::new(0.0, if up > 0.0 { 0.0 } else { h * 0.5 }, w, h * 0.5), 4.0, faded(ink, 0.2));
        }
        let p = send(class("NSBezierPath"), "bezierPath", &[]);
        let at = |x: f64, y: f64| CGPoint { x: w * 0.5 + x, y: cy + y };
        crate::drawing::add_line(p, &[at(-3.0, 1.5 * up), at(0.0, -1.5 * up), at(3.0, 1.5 * up)]);
        c.gstate.stroke_color = ink;
        crate::drawing::stroke(p, 1.5);
    }
}
extern "C-unwind" fn st_down(this: Id, _: Sel, event: Id) {
    if !view(this).is_some_and(|v| v.enabled) {
        return;
    }
    let up = pointer(this, event).y < view_bounds_rect(this as usize).size.height * 0.5;
    props::store(this, "pressed", Kind::Int, if up { 1 } else { 2 });
    let (low, high, step) = (real(this, "minValue", 0.0), real(this, "maxValue", 59.0), real(this, "increment", 1.0));
    let next = real(this, "doubleValue", 0.0) + if up { step } else { -step };
    let round = number(this, "valueWraps") & 0xff != 0;
    set_real(this, "doubleValue", if next > high { if round { low } else { high } } else if next < low { if round { high } else { low } } else { next });
    act(this);
}
extern "C-unwind" fn st_up(this: Id, _: Sel, _: Id) {
    props::store(this, "pressed", Kind::Int, 0);
    mark_window_of_view_dirty(this as usize);
}
extern "C-unwind" fn st_size(this: Id, _: Sel) -> CGSize {
    if number(this, "controlSize") == SMALL { CGSize { width: 15.0, height: 20.0 } } else { CGSize { width: 19.0, height: 24.0 } }
}

// ---------------------------------------------------------------- NSSwitch

fn is_on(this: Id) -> bool {
    view(this).is_some_and(|v| v.control_state != 0)
}
extern "C-unwind" fn sw_draw(this: Id, _: Sel, _dirty: CGRect) {
    let (Some(c), Some(v)) = (context(), view(this)) else { return };
    let b = view_bounds_rect(this as usize);
    let h = b.size.height.min(22.0);
    let track = CGRect::new(0.0, (b.size.height - h) * 0.5, b.size.width, h);
    let color = if is_on(this) { semantic("controlAccentColor") } else { faded(semantic("labelColor"), 0.2) };
    fill(c, track, h * 0.5, if v.enabled { color } else { faded(color, 0.5) });
    let (d, x) = (h - 4.0, if is_on(this) { b.size.width - h + 2.0 } else { 2.0 });
    fill(c, CGRect::new(x, track.origin.y + 2.0, d, d), d * 0.5, [1.0; 4]);
}
extern "C-unwind" fn sw_state(this: Id, _: Sel) -> isize {
    is_on(this) as isize
}
extern "C-unwind" fn sw_set_state(this: Id, _: Sel, on: isize) {
    if let Some(v) = store().lock().unwrap().views.get_mut(&(this as usize)) {
        v.control_state = (on != 0) as isize;
    }
    mark_window_of_view_dirty(this as usize);
}
extern "C-unwind" fn sw_up(this: Id, s: Sel, event: Id) {
    let (p, b) = (pointer(this, event), view_bounds_rect(this as usize));
    let inside = p.x >= 0.0 && p.y >= 0.0 && p.x < b.size.width && p.y < b.size.height;
    if inside {
        sw_click(this, s, NIL);
    }
}
extern "C-unwind" fn sw_down(_: Id, _: Sel, _: Id) {
    // What is pressed here is only decided where it is let go.
}
extern "C-unwind" fn sw_click(this: Id, _: Sel, _: Id) {
    if view(this).is_some_and(|v| v.enabled) {
        send(this, "setState:", &[!is_on(this) as usize]);
        act(this);
    }
}
extern "C-unwind" fn sw_size(this: Id, _: Sel) -> CGSize {
    match number(this, "controlSize") {
        1 => CGSize { width: 32.0, height: 18.0 },
        2 => CGSize { width: 26.0, height: 15.0 },
        _ => CGSize { width: 38.0, height: 22.0 },
    }
}

// ---------------------------------------------------------------- NSBox

const SEPARATOR: usize = 2;
const CUSTOM: usize = 4;
const NO_TITLE: usize = 0;
/// A line's frame has two points on each side of it.
const AROUND_LINE: f64 = 2.0;
fn box_kind(this: Id) -> usize {
    number(this, "boxType")
}
pub(crate) fn box_outside(this: Id) -> [f64; 4] {
    if box_kind(this) != SEPARATOR {
        return [0.0; 4];
    }
    let b = view_bounds_rect(this as usize);
    if b.size.width >= b.size.height { [AROUND_LINE, 0.0, AROUND_LINE, 0.0] } else { [0.0, AROUND_LINE, 0.0, AROUND_LINE] }
}
extern "C-unwind" fn bx_size(this: Id, _: Sel) -> CGSize {
    let b = view_bounds_rect(this as usize);
    match box_kind(this) {
        SEPARATOR if b.size.width >= b.size.height => CGSize { width: -1.0, height: 1.0 },
        SEPARATOR => CGSize { width: 1.0, height: -1.0 },
        _ => CGSize { width: -1.0, height: -1.0 },
    }
}
fn shows_title(this: Id) -> bool {
    box_kind(this) != SEPARATOR && box_kind(this) != CUSTOM && number(this, "titlePosition") != NO_TITLE && view(this).is_some_and(|v| !v.text.is_empty())
}
const TITLE_SIZE: f64 = 11.0;
fn title_room(this: Id) -> f64 {
    if shows_title(this) { line_height(TITLE_SIZE) + 4.0 } else { 0.0 }
}
extern "C-unwind" fn bx_draw(this: Id, _: Sel, _dirty: CGRect) {
    let (Some(c), Some(v)) = (context(), view(this)) else { return };
    let b = view_bounds_rect(this as usize);
    let (w, h) = (b.size.width, b.size.height);
    if number(this, "isTransparent") & 0xff != 0 {
        return;
    }
    let border = send(this, "borderColor", &[]);
    match box_kind(this) {
        SEPARATOR => {
            let line = if w >= h { CGRect::new(0.0, (h * 0.5).floor(), w, 1.0) } else { CGRect::new((w * 0.5).floor(), 0.0, 1.0, h) };
            c.gstate.fill_color = semantic("separatorColor");
            c.fill_rect(line);
        }
        CUSTOM => {
            let radius = real(this, "cornerRadius", 0.0);
            let wide = if number(this, "borderType") == 0 { 0.0 } else { real(this, "borderWidth", 1.0) };
            fill(c, b, radius, v.bg_color);
            if wide > 0.0 {
                let p = send(class("NSBezierPath"), "bezierPath", &[]);
                crate::drawing::add_rounded(p, CGRect::new(wide * 0.5, wide * 0.5, w - wide, h - wide), (radius - wide * 0.5).max(0.0));
                c.gstate.stroke_color = if border.is_null() { semantic("separatorColor") } else { colour(border) };
                crate::drawing::stroke(p, wide);
            }
        }
        _ => {
            let top = title_room(this);
            // This view counts up from its foot.
            fill(c, CGRect::new(0.0, 0.0, w, h - top), 6.0, faded(semantic("labelColor"), 0.05));
            if top > 0.0 {
                let line = CTLine::new(&v.text, CTFont::styled(&v.font_family, TITLE_SIZE, false), Some(semantic("labelColor")));
                line.draw_at(c, 6.0, h - TITLE_SIZE);
            }
        }
    }
}
extern "C-unwind" fn bx_content(this: Id, _: Sel) -> Id {
    let there = props::load(this, "contentView") as Id;
    if !there.is_null() || box_kind(this) == SEPARATOR {
        return there;
    }
    let b = view_bounds_rect(this as usize);
    let new = make_view_with_frame(CGRect::new(0.0, 0.0, b.size.width, b.size.height - title_room(this)));
    set_content(this, new);
    new
}
/// The view inside fills the box, less its title.
pub(crate) fn set_content(this: Id, new: Id) {
    let old = props::load(this, "contentView") as Id;
    if old == new {
        return;
    }
    if !old.is_null() {
        send(old, "removeFromSuperview", &[]);
    }
    props::store(this, "contentView", Kind::Strong, new as u64);
    if new.is_null() {
        return;
    }
    if crate::autolayout::keeps_its_frame(new) {
        const FILLS: usize = 2 | 16;
        send(new, "setAutoresizingMask:", &[FILLS]);
        let b = view_bounds_rect(this as usize);
        set_view_frame(new, CGRect::new(0.0, 0.0, b.size.width, b.size.height - title_room(this)));
    }
    if view(new).is_some_and(|v| v.superview != this as usize) {
        view_add_subview(this, new);
    }
}
extern "C-unwind" fn bx_set_content(this: Id, _: Sel, new: Id) {
    set_content(this, new);
}
extern "C-unwind" fn bx_fill_color(this: Id, _: Sel) -> Id {
    let [r, g, b, a] = view(this).map_or([0.0; 4], |v| v.bg_color);
    crate::color::make_color(r, g, b, a)
}

pub fn register() {
    use obuntu_abi_foundation::payload::{override_class_method, subclass};
    let whole = |c: Id, keys: &[(&'static str, u64)]| keys.iter().for_each(|&(k, usual)| props::property(c as *mut _, k, Kind::Int, None, usual));
    let p = class("NSProgressIndicator");
    give_values(p);
    whole(p, &[("style", 0), ("controlSize", 0), ("usesThreadedAnimation", 1), ("controlTint", 0)]);
    props::property(p as *mut _, "displayedWhenStopped", Kind::Int, Some("isDisplayedWhenStopped"), 1);
    props::property(p as *mut _, "bezeled", Kind::Int, Some("isBezeled"), 1);
    replace(p, &[
        ("drawRect:", pi_draw as P),
        ("isFlipped", yes as P),
        ("intrinsicContentSize", pi_size as P),
        ("sizeToFit", pi_fit as P),
        ("startAnimation:", pi_start as P),
        ("stopAnimation:", pi_stop as P),
        ("incrementBy:", pi_add as P),
        ("isIndeterminate", pi_endless as P),
        ("setIndeterminate:", pi_set_endless as P),
    ]);

    let s = class("NSSlider");
    give_values(s);
    whole(s, &[("numberOfTickMarks", 0), ("tickMarkPosition", 0), ("allowsTickMarkValuesOnly", 0), ("sliderType", 0)]);
    props::property(s as *mut _, "continuous", Kind::Int, Some("isContinuous"), 1);
    props::property(s as *mut _, "altIncrementValue", Kind::Real, None, 0);
    props::property(s as *mut _, "trackFillColor", Kind::Strong, None, 0);
    for (sel, f) in [("sliderWithTarget:action:", sl_with as P), ("sliderWithValue:minValue:maxValue:target:action:", sl_with_range as P)] {
        override_class_method(s as *mut _, sel, f);
    }
    replace(s, &[
        ("drawRect:", sl_draw as P),
        ("isVertical", sl_upright as P),
        ("setVertical:", sl_set_upright as P),
        ("mouseDown:", sl_down as P),
        ("mouseDragged:", sl_down as P),
        ("mouseUp:", sl_up as P),
        ("intrinsicContentSize", sl_size as P),
    ]);

    let st = subclass("NSStepper", "NSControl");
    give_values(st);
    whole(st, &[("valueWraps", 1), ("autorepeat", 1)]);
    props::property(st as *mut _, "increment", Kind::Real, None, 1f64.to_bits());
    replace(st, &[("drawRect:", st_draw as P), ("mouseDown:", st_down as P), ("mouseUp:", st_up as P), ("intrinsicContentSize", st_size as P)]);

    let sw = subclass("NSSwitch", "NSControl");
    replace(sw, &[
        ("drawRect:", sw_draw as P),
        ("state", sw_state as P),
        ("setState:", sw_set_state as P),
        ("integerValue", sw_state as P),
        ("setIntegerValue:", sw_set_state as P),
        ("mouseDown:", sw_down as P),
        ("mouseUp:", sw_up as P),
        ("performClick:", sw_click as P),
        ("intrinsicContentSize", sw_size as P),
    ]);

    let b = class("NSBox");
    whole(b, &[("boxType", 0), ("titlePosition", 2), ("borderType", 3)]);
    props::property(b as *mut _, "transparent", Kind::Int, Some("isTransparent"), 0);
    props::property(b as *mut _, "borderColor", Kind::Strong, None, 0);
    props::property(b as *mut _, "borderWidth", Kind::Real, None, 1f64.to_bits());
    props::property(b as *mut _, "cornerRadius", Kind::Real, None, 0);
    replace(b, &[
        ("drawRect:", bx_draw as P),
        ("contentView", bx_content as P),
        ("setContentView:", bx_set_content as P),
        ("fillColor", bx_fill_color as P),
        ("intrinsicContentSize", bx_size as P),
    ]);
}
