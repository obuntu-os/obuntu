//! `NSComboButton`: a button that does one thing, with an arrow beside it that opens a menu of more.

use crate::choices::{cut, fade, font, number, redraw, semantic};
use crate::controls::view;
use crate::drawing::{context, draw_image, draw_template, image_size};
use crate::views::view_bounds_rect;
use obuntu_abi_foundation::props::{self, properties, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_bridge_cg::{CGPoint, CGRect, CGSize, CTLine};

const EDGE: f64 = 11.0;
const GAP: f64 = 6.0;
const ARROW: f64 = 22.0;
/// The parts are told apart by a line; in the other style they are one.
const SPLIT: usize = 0;
/// Which part is pressed.
const NONE: u64 = 0;
const MAIN: u64 = 1;
const MENU: u64 = 2;

fn made(c: Id, title: Id, image: Id, menu: Id, target: Id, action: Sel) -> Id {
    let b = objc_autorelease(send(send(c, "alloc", &[]), "init", &[]));
    send(b, "setTitle:", &[title as usize]);
    send(b, "setImage:", &[image as usize]);
    send(b, "setMenu:", &[menu as usize]);
    send(b, "setTarget:", &[target as usize]);
    send(b, "setAction:", &[action as usize]);
    send(b, "sizeToFit", &[]);
    b
}
extern "C-unwind" fn with_title(c: Id, _: Sel, title: Id, menu: Id, target: Id, action: Sel) -> Id {
    made(c, title, NIL, menu, target, action)
}
extern "C-unwind" fn with_image(c: Id, _: Sel, image: Id, menu: Id, target: Id, action: Sel) -> Id {
    made(c, NIL, image, menu, target, action)
}
extern "C-unwind" fn with_both(c: Id, _: Sel, title: Id, image: Id, menu: Id, target: Id, action: Sel) -> Id {
    made(c, title, image, menu, target, action)
}
extern "C-unwind" fn title(b: Id, _: Sel) -> Id {
    match props::load(b, "title") as Id {
        t if t.is_null() => text(""),
        t => t,
    }
}
extern "C-unwind" fn set_title(b: Id, _: Sel, t: Id) {
    props::store(b, "title", Kind::Copy, t as u64);
    redraw(b);
}
extern "C-unwind" fn set_image(b: Id, _: Sel, i: Id) {
    props::store(b, "image", Kind::Strong, i as u64);
    redraw(b);
}
extern "C-unwind" fn set_style(b: Id, _: Sel, s: usize) {
    props::store(b, "style", Kind::Int, s as u64);
    redraw(b);
}
fn words(b: Id) -> String {
    string(title(b, std::ptr::null())).unwrap_or_default()
}
extern "C-unwind" fn draw(b: Id, _: Sel, _dirty: CGRect) {
    let (Some(c), Some(v)) = (context(), view(b)) else { return };
    let r = view_bounds_rect(b as usize);
    let (w, h) = (r.size.width, r.size.height);
    let split = w - ARROW;
    let round = 6f64.min(h * 0.5);
    let color = semantic("controlColor");
    c.gstate.fill_color = fade(color, v.enabled);
    c.fill_rounded_rect(r, round);
    let pressed = props::load(b, "pressedPart");
    if pressed != NONE {
        c.save_gstate();
        c.clip_to_rect(if pressed == MAIN { CGRect::new(0.0, 0.0, split, h) } else { CGRect::new(split, 0.0, ARROW, h) });
        c.gstate.fill_color = [color[0], color[1], color[2], 0.25];
        c.fill_rounded_rect(r, round);
        c.restore_gstate();
    }
    let ink = fade(semantic("controlTextColor"), v.enabled);
    if number(b, "style") == SPLIT {
        c.gstate.fill_color = fade(semantic("separatorColor"), v.enabled);
        c.fill_rect(CGRect::new(split, h * 0.2, 1.0, h * 0.6));
    }
    let image = props::load(b, "image") as Id;
    let size = image_size(image);
    let words = words(b);
    let mut x = EDGE;
    if size.width > 0.0 {
        let scale = ((h - 4.0) / size.height).min(1.0);
        let wide = size.width * scale;
        // Alone, it stands in the middle of its part.
        let at = if words.is_empty() { (split - wide) * 0.5 } else { x };
        let to = CGRect::new(at, (h - size.height * scale) * 0.5, wide, size.height * scale);
        if crate::image::image_is_template(image as usize) { draw_template(image, to, ink) } else { draw_image(image, to, CGRect::default(), 2, if v.enabled { 1.0 } else { 0.4 }, true) }
        x += wide + GAP;
    }
    if !words.is_empty() {
        let (f, points) = font(b);
        let shown = cut(&words, &f, (split - x - 2.0).max(1.0));
        CTLine::new(&shown, f, Some(ink)).draw_at(c, x, h * 0.5 + points * 0.35);
    }
    let (x, y) = (split + ARROW * 0.5, h * 0.5 - 1.5);
    c.gstate.stroke_color = ink;
    let p = send(class("NSBezierPath"), "bezierPath", &[]);
    crate::drawing::add_line(p, &[CGPoint { x: x - 3.5, y }, CGPoint { x, y: y + 3.0 }, CGPoint { x: x + 3.5, y }]);
    crate::drawing::stroke(p, 1.4);
}
extern "C-unwind" fn size(b: Id, _: Sel) -> CGSize {
    const HEIGHTS: [f64; 5] = [24.0, 20.0, 16.0, 28.0, 36.0];
    let (f, _) = font(b);
    let (words, image) = (words(b), image_size(props::load(b, "image") as Id).width);
    let title = if words.is_empty() { 0.0 } else { CTLine::new(&words, f, None).measure_width() };
    CGSize { width: (title + image + if title > 0.0 && image > 0.0 { GAP } else { 0.0 }).ceil() + 2.0 * EDGE + ARROW, height: HEIGHTS[number(b, "controlSize").min(4)] }
}
/// The part a point of an event is in.
fn part(b: Id, event: Id) -> u64 {
    let at = crate::indicators::pointer(b, event);
    let r = view_bounds_rect(b as usize);
    let inside = (0.0..r.size.width).contains(&at.x) && (0.0..r.size.height).contains(&at.y);
    if !inside { NONE } else if at.x >= r.size.width - ARROW { MENU } else { MAIN }
}
fn press(b: Id, part: u64) {
    props::store(b, "pressedPart", Kind::Int, part);
    redraw(b);
}
fn open_menu(b: Id) {
    let menu = send(b, "menu", &[]);
    if menu.is_null() {
        return;
    }
    press(b, MENU);
    let r = view_bounds_rect(b as usize);
    let picked = crate::menus::open_at(menu, NIL, CGPoint { x: 0.0, y: r.size.height + 2.0 }, b, r.size.width);
    press(b, NONE);
    // What was picked has done what it does by now.
    let _ = picked;
}
extern "C-unwind" fn down(b: Id, _: Sel, event: Id) {
    if !view(b).is_some_and(|v| v.enabled) {
        return;
    }
    match part(b, event) {
        MENU => open_menu(b),
        p => press(b, p),
    }
}
extern "C-unwind" fn up(b: Id, s: Sel, event: Id) {
    let was = props::load(b, "pressedPart");
    press(b, NONE);
    if was == MAIN && part(b, event) == MAIN {
        click(b, s, NIL);
    }
}
extern "C-unwind" fn click(b: Id, _: Sel, _: Id) {
    if let Some(v) = view(b).filter(|v| v.enabled) {
        if v.action_sel == 0 { open_menu(b) } else { crate::bindings::act(b, v.action_sel, v.target) }
    }
}

pub(crate) fn register() {
    let c = define::<()>("NSComboButton", "NSControl");
    class_methods(c, &[
        ("comboButtonWithTitle:menu:target:action:", with_title as P), ("comboButtonWithImage:menu:target:action:", with_image as P), ("comboButtonWithTitle:image:menu:target:action:", with_both as P),
    ]);
    properties(c as *mut _, Kind::Strong, &["image", "menu"]);
    properties(c as *mut _, Kind::Int, &["style", "imageScaling"]);
    use obuntu_abi_foundation::payload::override_method;
    for (s, f) in [
        ("title", title as P), ("setTitle:", set_title as P), ("setImage:", set_image as P), ("setStyle:", set_style as P), ("drawRect:", draw as P), ("intrinsicContentSize", size as P), ("fittingSize", size as P), ("mouseDown:", down as P),
        ("mouseUp:", up as P), ("performClick:", click as P),
    ] {
        override_method(c as *mut _, s, f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DONE: AtomicUsize = AtomicUsize::new(0);
    extern "C-unwind" fn did(_: Id, _: Sel, _from: Id) {
        DONE.fetch_add(1, Ordering::AcqRel);
    }
    #[test]
    fn it_does_its_own_thing_and_has_a_menu() {
        crate::init_appkit_classes();
        pooled(|| {
            let t = define::<()>("ObuntuComboTarget", "NSObject");
            methods(t, &[("did:", did as P)]);
            let target = objc_autorelease(send(t, "new", &[]));
            let menu = objc_autorelease(send(class("NSMenu"), "new", &[]));
            let b = send_five(class("NSComboButton"), "comboButtonWithTitle:menu:target:action:", [text("Save") as usize, menu as usize, target as usize, obuntu_abi_objc::selector::intern_sel("did:") as usize]);
            assert_eq!(string(send(b, "title", &[])).as_deref(), Some("Save"));
            assert_eq!(send(b, "menu", &[]), menu);
            let r = view_bounds_rect(b as usize);
            assert!(r.size.width > 60.0 && r.size.height == 24.0, "{r:?}");
            send(b, "performClick:", &[0]);
            assert_eq!(DONE.load(Ordering::Acquire), 1);
            send(b, "setEnabled:", &[0]);
            send(b, "performClick:", &[0]);
            assert_eq!(DONE.load(Ordering::Acquire), 1);
        });
    }
    fn send_five(o: Id, m: &str, a: [usize; 4]) -> Id {
        send(o, m, &a)
    }
}
