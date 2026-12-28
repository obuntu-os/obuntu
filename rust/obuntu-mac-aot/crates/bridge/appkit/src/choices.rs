//! Controls that pick one of several: `NSPopUpButton` and `NSSegmentedControl`.

use crate::controls::{line_height, view};
use crate::drawing::{colour, context, draw_image, draw_template, image_size};
use crate::views::{mark_window_of_view_dirty, view_bounds_rect};
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_bridge_cg::{CGContext, CGPoint, CGRect, CGSize, CTFont, CTLine};

pub(crate) fn semantic(name: &str) -> [f32; 4] {
    colour(send(class("NSColor"), name, &[]))
}
pub(crate) fn number(o: Id, message: &str) -> usize {
    send(o, message, &[]) as usize
}
pub(crate) fn redraw(o: Id) {
    crate::autolayout::may_have_changed();
    mark_window_of_view_dirty(o as usize);
}
pub(crate) fn fade(c: [f32; 4], live: bool) -> [f32; 4] {
    if live { c } else { [c[0], c[1], c[2], c[3] * 0.4] }
}

// ---------------------------------------------------------------- NSPopUpButton

fn menu(this: Id) -> Id {
    let there = props::load(this, "menu") as Id;
    if !there.is_null() {
        return there;
    }
    let new = objc_autorelease(send(send(class("NSMenu"), "alloc", &[]), "initWithTitle:", &[text("") as usize]));
    props::store(this, "menu", Kind::Strong, new as u64);
    new
}
fn items(this: Id) -> Vec<Id> {
    list(send(menu(this), "itemArray", &[]))
}
fn pulls_down(this: Id) -> bool {
    props::load(this, "pullsDown") != 0
}
/// The number of the chosen item. One is chosen by itself as soon as there are any, except
/// in a menu that pulls down, whose first item is its title.
fn chosen(this: Id) -> isize {
    let all = items(this);
    let kept = props::load_or(this, "selectedItem", 0) as Id;
    if let Some(i) = all.iter().position(|&i| i == kept && !kept.is_null()) {
        return i as isize;
    }
    if all.is_empty() || props::load(this, "nothingChosen") != 0 { -1 } else { 0 }
}
fn choose(this: Id, i: isize) {
    let all = items(this);
    let item = usize::try_from(i).ok().and_then(|i| all.get(i)).copied().unwrap_or(NIL);
    let changes = number(this, "altersStateOfSelectedItem") & 0xff != 0 && !pulls_down(this);
    if changes {
        all.iter().filter(|&&o| o != item && number(o, "state") != 0).for_each(|&o| {
            send(o, "setState:", &[0]);
        });
        if !item.is_null() {
            send(item, "setState:", &[1]);
        }
    }
    props::store(this, "selectedItem", Kind::Strong, item as u64);
    props::store(this, "nothingChosen", Kind::Int, item.is_null() as u64);
    redraw(this);
}
/// What the button shows: the chosen item, or the title of a menu that pulls down.
fn shown(this: Id) -> (String, Id) {
    let all = items(this);
    let item = if pulls_down(this) { all.first().copied() } else { usize::try_from(chosen(this)).ok().and_then(|i| all.get(i).copied()) };
    let Some(item) = item else { return (view(this).map_or(String::new(), |v| v.text), send(this, "image", &[])) };
    (string(send(item, "title", &[])).unwrap_or_default(), send(item, "image", &[]))
}
extern "C-unwind" fn pp_init(this: Id, _: Sel, frame: CGRect, down: bool) -> Id {
    let f: extern "C-unwind" fn(Id, Sel, CGRect) -> Id = unsafe {
        std::mem::transmute(obuntu_abi_objc::runtime::class_getMethodImplementation(class("NSButton") as *const _, obuntu_abi_objc::selector::intern_sel("initWithFrame:")))
    };
    let this = f(this, obuntu_abi_objc::selector::intern_sel("initWithFrame:"), frame);
    props::store(this, "pullsDown", Kind::Int, down as u64);
    this
}
extern "C-unwind" fn pp_with_menu(c: Id, _: Sel, m: Id, target: Id, action: Sel) -> Id {
    let b = send(send(c, "alloc", &[]), "init", &[]);
    send(b, "setMenu:", &[m as usize]);
    send(b, "setTarget:", &[target as usize]);
    send(b, "setAction:", &[action as usize]);
    send(b, "sizeToFit", &[]);
    objc_autorelease(b)
}
extern "C-unwind" fn pp_menu(this: Id, _: Sel) -> Id {
    menu(this)
}
extern "C-unwind" fn pp_set_menu(this: Id, _: Sel, m: Id) {
    props::store(this, "menu", Kind::Strong, m as u64);
    props::store(this, "nothingChosen", Kind::Int, 0);
    let ticked = items(this).iter().position(|&i| number(i, "state") == 1);
    choose(this, ticked.map_or(if items(this).is_empty() { -1 } else { 0 }, |i| i as isize));
    props::store(this, "nothingChosen", Kind::Int, 0);
}
/// An item of the same title moves to where it is added, as there is only one of each.
fn insert(this: Id, title: Id, at: usize) {
    let m = menu(this);
    let old = send(m, "indexOfItemWithTitle:", &[title as usize]) as isize;
    if old >= 0 {
        send(m, "removeItemAtIndex:", &[old as usize]);
    }
    let first = number(m, "numberOfItems") == 0;
    let at = at.min(number(m, "numberOfItems"));
    send(m, "insertItemWithTitle:action:keyEquivalent:atIndex:", &[title as usize, 0, text("") as usize, at]);
    if first {
        choose(this, 0);
    }
    redraw(this);
}
extern "C-unwind" fn pp_add(this: Id, _: Sel, title: Id) {
    insert(this, title, usize::MAX);
}
extern "C-unwind" fn pp_add_all(this: Id, _: Sel, titles: Id) {
    list(titles).into_iter().for_each(|t| insert(this, t, usize::MAX));
}
extern "C-unwind" fn pp_insert(this: Id, _: Sel, title: Id, at: isize) {
    insert(this, title, at.max(0) as usize);
}
extern "C-unwind" fn pp_remove_titled(this: Id, s: Sel, title: Id) {
    pp_remove(this, s, send(menu(this), "indexOfItemWithTitle:", &[title as usize]) as isize);
}
extern "C-unwind" fn pp_remove(this: Id, _: Sel, i: isize) {
    let now = chosen(this);
    if i < 0 || i as usize >= items(this).len() {
        return;
    }
    send(menu(this), "removeItemAtIndex:", &[i as usize]);
    if i == now {
        choose(this, if items(this).is_empty() { -1 } else { 0 });
        props::store(this, "nothingChosen", Kind::Int, 0);
    }
    redraw(this);
}
extern "C-unwind" fn pp_remove_all(this: Id, _: Sel) {
    send(menu(this), "removeAllItems", &[]);
    choose(this, -1);
    props::store(this, "nothingChosen", Kind::Int, 0);
}
extern "C-unwind" fn pp_items(this: Id, _: Sel) -> Id {
    send(menu(this), "itemArray", &[])
}
extern "C-unwind" fn pp_count(this: Id, _: Sel) -> usize {
    items(this).len()
}
extern "C-unwind" fn pp_titles(this: Id, _: Sel) -> Id {
    array(items(this).into_iter().map(|i| send(i, "title", &[])).collect())
}
extern "C-unwind" fn pp_at(this: Id, _: Sel, i: isize) -> Id {
    usize::try_from(i).ok().and_then(|i| items(this).get(i).copied()).unwrap_or(NIL)
}
extern "C-unwind" fn pp_title_at(this: Id, s: Sel, i: isize) -> Id {
    let item = pp_at(this, s, i);
    if item.is_null() { text("") } else { send(item, "title", &[]) }
}
extern "C-unwind" fn pp_last(this: Id, _: Sel) -> Id {
    items(this).last().copied().unwrap_or(NIL)
}
extern "C-unwind" fn pp_titled(this: Id, _: Sel, t: Id) -> Id {
    send(menu(this), "itemWithTitle:", &[t as usize])
}
extern "C-unwind" fn pp_index(this: Id, _: Sel, i: Id) -> isize {
    send(menu(this), "indexOfItem:", &[i as usize]) as isize
}
extern "C-unwind" fn pp_index_titled(this: Id, _: Sel, t: Id) -> isize {
    send(menu(this), "indexOfItemWithTitle:", &[t as usize]) as isize
}
extern "C-unwind" fn pp_index_tagged(this: Id, _: Sel, t: isize) -> isize {
    send(menu(this), "indexOfItemWithTag:", &[t as usize]) as isize
}
extern "C-unwind" fn pp_index_for(this: Id, _: Sel, o: Id) -> isize {
    items(this).iter().position(|&i| {
        let own = send(i, "representedObject", &[]);
        own == o || !own.is_null() && asks(own, "isEqual:", &[o as usize])
    }).map_or(-1, |i| i as isize)
}
extern "C-unwind" fn pp_chosen(this: Id, _: Sel) -> isize {
    chosen(this)
}
extern "C-unwind" fn pp_chosen_item(this: Id, s: Sel) -> Id {
    pp_at(this, s, chosen(this))
}
extern "C-unwind" fn pp_chosen_title(this: Id, s: Sel) -> Id {
    let i = pp_chosen_item(this, s);
    if i.is_null() { NIL } else { send(i, "title", &[]) }
}
extern "C-unwind" fn pp_chosen_tag(this: Id, s: Sel) -> isize {
    let i = pp_chosen_item(this, s);
    if i.is_null() { -1 } else { send(i, "tag", &[]) as isize }
}
extern "C-unwind" fn pp_choose(this: Id, _: Sel, i: isize) {
    choose(this, i);
}
extern "C-unwind" fn pp_choose_item(this: Id, s: Sel, i: Id) {
    choose(this, if i.is_null() { -1 } else { pp_index(this, s, i) });
}
extern "C-unwind" fn pp_choose_titled(this: Id, s: Sel, t: Id) {
    choose(this, pp_index_titled(this, s, t));
}
extern "C-unwind" fn pp_choose_tagged(this: Id, s: Sel, t: isize) -> bool {
    let i = pp_index_tagged(this, s, t);
    if i >= 0 {
        choose(this, i);
    }
    i >= 0
}
/// Its title is one of its items', which is added if need be.
extern "C-unwind" fn pp_set_title(this: Id, s: Sel, t: Id) {
    if pulls_down(this) {
        match items(this).first() {
            Some(&i) => {
                send(i, "setTitle:", &[t as usize]);
            }
            None => insert(this, t, 0),
        }
        return redraw(this);
    }
    if pp_index_titled(this, s, t) < 0 {
        insert(this, t, usize::MAX);
    }
    pp_choose_titled(this, s, t);
}
extern "C-unwind" fn pp_title(this: Id, _: Sel) -> Id {
    text(&shown(this).0)
}
extern "C-unwind" fn pp_show_chosen(this: Id, _: Sel) {
    redraw(this);
}
const ARROWS: f64 = 24.0;
const EDGE: f64 = 11.0;
const GAP: f64 = 6.0;
pub(crate) fn font(this: Id) -> (CTFont, f64) {
    view(this).map_or_else(|| (CTFont::styled("", 13.0, false), 13.0), |v| (CTFont::styled(&v.font_family, v.font_size, v.font_bold), v.font_size))
}
fn has_arrows(this: Id) -> bool {
    props::load_or(this, "arrowPosition", 1) != 0
}
extern "C-unwind" fn pp_draw(this: Id, _: Sel, _dirty: CGRect) {
    let (Some(c), Some(v)) = (context(), view(this)) else { return };
    let b = view_bounds_rect(this as usize);
    let (w, h) = (b.size.width, b.size.height);
    let bordered = number(this, "isBordered") & 0xff != 0;
    let edge = if bordered { EDGE } else { 2.0 };
    if bordered {
        let mut color = semantic("controlColor");
        if number(this, "isHighlighted") & 0xff != 0 {
            color[3] = (color[3] + 0.2).min(1.0);
        }
        c.gstate.fill_color = fade(color, v.enabled);
        c.fill_rounded_rect(b, 6f64.min(h * 0.5));
    }
    let tint = send(this, "contentTintColor", &[]);
    let ink = fade(if tint.is_null() { semantic("controlTextColor") } else { colour(tint) }, v.enabled);
    let (title, image) = shown(this);
    let position = number(this, "imagePosition");
    const ONLY_IMAGE: usize = 1;
    let mut x = edge;
    let size = image_size(image);
    if size.width > 0.0 {
        let scale = ((h - 2.0) / size.height).min(1.0);
        let to = CGRect::new(x, (h - size.height * scale) * 0.5, size.width * scale, size.height * scale);
        if crate::image::image_is_template(image as usize) { draw_template(image, to, ink) } else { draw_image(image, to, CGRect::default(), 2, if v.enabled { 1.0 } else { 0.4 }, true) }
        x += to.size.width + GAP;
    }
    let arrows = if !has_arrows(this) { 0.0 } else if bordered { ARROWS } else { 18.0 };
    if !(position == ONLY_IMAGE && size.width > 0.0) {
        let (f, points) = font(this);
        let shown = cut(&title, &f, (w - x - arrows - 2.0).max(1.0));
        CTLine::new(&shown, f, Some(ink)).draw_at(c, x, h * 0.5 + points * 0.35);
    }
    if arrows > 0.0 {
        let mid = (w - if bordered { 12.0 } else { 9.0 }, h * 0.5);
        c.gstate.stroke_color = ink;
        let ways: &[f64] = if pulls_down(this) { &[0.0] } else { &[-1.0, 1.0] };
        for &way in ways {
            let p = send(class("NSBezierPath"), "bezierPath", &[]);
            // Two that point up and down, or one down in a menu that pulls down.
            let (y, d) = if way < 0.0 { (mid.1 - 2.5, -2.5) } else { (mid.1 + if way > 0.0 { 2.5 } else { -1.5 }, 2.5) };
            crate::drawing::add_line(p, &[CGPoint { x: mid.0 - 3.0, y }, CGPoint { x: mid.0, y: y + d }, CGPoint { x: mid.0 + 3.0, y }]);
            crate::drawing::stroke(p, 1.4);
        }
    }
}
pub(crate) fn cut(text: &str, f: &CTFont, room: f64) -> String {
    crate::controls::truncate(text, f, room)
}
const HEIGHTS: [f64; 5] = [24.0, 20.0, 16.0, 28.0, 36.0];
/// As wide as its widest item, so that choosing does not change it.
extern "C-unwind" fn pp_size(this: Id, _: Sel) -> CGSize {
    let (f, points) = font(this);
    let bordered = number(this, "isBordered") & 0xff != 0;
    let all = if pulls_down(this) { items(this).into_iter().take(1).collect() } else { items(this) };
    const ONLY_IMAGE: usize = 1;
    let only_image = number(this, "imagePosition") == ONLY_IMAGE;
    let of = |i: Id| {
        let image = image_size(send(i, "image", &[])).width;
        let title = if only_image && image > 0.0 { 0.0 } else { CTLine::new(&string(send(i, "title", &[])).unwrap_or_default(), f.clone(), None).measure_width() };
        title + image + if title > 0.0 && image > 0.0 { GAP } else { 0.0 }
    };
    let widest = all.into_iter().map(of).fold(0.0, f64::max).ceil();
    let around = 2.0 * if bordered { EDGE } else { 2.0 } + if has_arrows(this) { ARROWS } else { 0.0 };
    CGSize { width: widest + around, height: if bordered { HEIGHTS[number(this, "controlSize").min(4)] } else { line_height(points) } }
}
/// Opens its menu; what is chosen there is chosen here.
extern "C-unwind" fn pp_down(this: Id, _: Sel, _event: Id) {
    if view(this).is_some_and(|v| v.enabled) {
        send(this, "performClick:", &[0]);
    }
}
extern "C-unwind" fn pp_up(_: Id, _: Sel, _: Id) {
    // The menu takes everything from the press on.
}
extern "C-unwind" fn pp_click(this: Id, _: Sel, _: Id) {
    let Some(v) = view(this).filter(|v| v.enabled) else { return };
    notify("NSPopUpButtonWillPopUpNotification", this, NIL);
    let m = menu(this);
    let all = items(this);
    let b = view_bounds_rect(this as usize);
    let down = pulls_down(this);
    // The first item of one that pulls down is its title, and is not in the open menu.
    let title = all.first().copied().filter(|i| down && number(*i, "isHidden") & 0xff == 0);
    if let Some(t) = title {
        send(t, "setHidden:", &[1]);
    }
    let now = if down { NIL } else { pp_at(this, std::ptr::null(), chosen(this)) };
    send(this, "highlight:", &[1]);
    let picked = crate::menus::open_at(m, now, CGPoint { x: 0.0, y: if down { b.size.height + 2.0 } else { 0.0 } }, this, b.size.width);
    send(this, "highlight:", &[0]);
    if let Some(t) = title {
        send(t, "setHidden:", &[0]);
    }
    let Some(picked) = picked else { return };
    if let Some(i) = all.iter().position(|&i| i == picked) {
        choose(this, i as isize);
    }
    // An item's own action goes before the button's.
    if send(picked, "action", &[]).is_null() {
        crate::bindings::act(this, v.action_sel, v.target);
    } else {
        crate::bindings::changed(this);
    }
}

// ---------------------------------------------------------------- NSSegmentedControl

#[derive(Clone)]
struct Segment {
    label: String,
    image: Held,
    /// 0 is as wide as what is in it.
    width: f64,
    tag: isize,
    enabled: bool,
    selected: bool,
    menu: Held,
    tip: Held,
}
impl Default for Segment {
    fn default() -> Segment {
        Segment { label: String::new(), image: Held::default(), width: 0.0, tag: 0, enabled: true, selected: false, menu: Held::default(), tip: Held::default() }
    }
}
#[derive(Default)]
struct Segments {
    all: Vec<Segment>,
    last: isize,
    pressed: Option<usize>,
}
fn segments<R>(this: Id, f: impl FnOnce(&mut Segments) -> R) -> R {
    with::<Segments, R>(props::companion::<Segments>(this, "segments"), f)
}
fn alter(this: Id, i: isize, f: impl FnOnce(&mut Segment)) {
    segments(this, |s| usize::try_from(i).ok().and_then(|i| s.all.get_mut(i)).map(f));
    redraw(this);
}
fn at<R>(this: Id, i: isize, usual: R, f: impl FnOnce(&Segment) -> R) -> R {
    segments(this, |s| match usize::try_from(i).ok().and_then(|i| s.all.get(i)) {
        Some(x) => f(x),
        None => usual,
    })
}
/// `NSSegmentSwitchTracking`: one of them, any of them, or none for longer than a press.
const ANY: usize = 1;
const MOMENTARY: usize = 2;
fn select(this: Id, i: isize, on: bool) {
    let one = number(this, "trackingMode") != ANY;
    segments(this, |s| {
        if one && on {
            s.all.iter_mut().for_each(|x| x.selected = false);
        }
        if let Some(x) = usize::try_from(i).ok().and_then(|i| s.all.get_mut(i)) {
            x.selected = on;
        }
        s.last = i;
    });
    redraw(this);
}
fn widths(this: Id) -> Vec<f64> {
    let (f, _) = font(this);
    let all = segments(this, |s| s.all.clone());
    let mut wide: Vec<f64> = all
        .iter()
        .map(|s| {
            let image = image_size(s.image.get()).width;
            let label = CTLine::new(&s.label, f.clone(), None).measure_width().ceil();
            if s.width > 0.0 { s.width } else { label + image + if label > 0.0 && image > 0.0 { 4.0 } else { 0.0 } + 18.0 }
        })
        .collect();
    // Room that is left over is shared among those with no width of their own.
    let spare = view_bounds_rect(this as usize).size.width - wide.iter().sum::<f64>();
    let free = all.iter().filter(|s| s.width <= 0.0).count();
    if spare > 0.0 && free > 0 {
        wide.iter_mut().zip(&all).filter(|(_, s)| s.width <= 0.0).for_each(|(w, _)| *w += spare / free as f64);
    }
    wide
}
extern "C-unwind" fn sg_draw(this: Id, _: Sel, _dirty: CGRect) {
    let (Some(c), Some(v)) = (context(), view(this)) else { return };
    let b = view_bounds_rect(this as usize);
    let h = b.size.height;
    let wide = widths(this);
    let all = b.size.width.min(wide.iter().sum());
    c.gstate.fill_color = fade(semantic("controlColor"), v.enabled);
    let radius = 6f64.min(h * 0.5);
    c.fill_rounded_rect(CGRect::new(0.0, 0.0, all, h), radius);
    let (all_of, pressed) = segments(this, |s| (s.all.clone(), s.pressed));
    let (f, points) = font(this);
    let mut x = 0.0;
    for (i, (s, w)) in all_of.iter().zip(&wide).enumerate() {
        let lit = s.selected || pressed == Some(i);
        if lit {
            c.gstate.fill_color = fade(semantic("controlAccentColor"), v.enabled && s.enabled);
            c.fill_rounded_rect(CGRect::new(x + 1.0, 1.0, w - 2.0, h - 2.0), radius - 1.0);
        } else if i > 0 && !all_of[i - 1].selected {
            c.gstate.fill_color = semantic("separatorColor");
            c.fill_rect(CGRect::new(x - 0.5, h * 0.25, 1.0, h * 0.5));
        }
        let ink = fade(if lit { [1.0; 4] } else { semantic("controlTextColor") }, v.enabled && s.enabled);
        draw_inside(c, s, CGRect::new(x, 0.0, *w, h), &f, points, ink);
        x += w;
    }
}
fn draw_inside(c: &mut CGContext, s: &Segment, r: CGRect, f: &CTFont, points: f64, ink: [f32; 4]) {
    let size = image_size(s.image.get());
    let label = cut(&s.label, f, (r.size.width - size.width - 6.0).max(1.0));
    let taken = if s.label.is_empty() { 0.0 } else { CTLine::new(&label, f.clone(), None).measure_width() };
    let gap = if taken > 0.0 && size.width > 0.0 { 4.0 } else { 0.0 };
    let mut x = r.origin.x + (r.size.width - taken - gap - size.width) * 0.5;
    if size.width > 0.0 {
        let to = CGRect::new(x, (r.size.height - size.height) * 0.5, size.width, size.height);
        if crate::image::image_is_template(s.image.get() as usize) { draw_template(s.image.get(), to, ink) } else { draw_image(s.image.get(), to, CGRect::default(), 2, 1.0, true) }
        x += size.width + gap;
    }
    if taken > 0.0 {
        CTLine::new(&label, f.clone(), Some(ink)).draw_at(c, x, r.size.height * 0.5 + points * 0.35);
    }
}
fn under(this: Id, event: Id) -> Option<usize> {
    let p = crate::indicators::pointer(this, event);
    if p.y < 0.0 || p.y > view_bounds_rect(this as usize).size.height || p.x < 0.0 {
        return None;
    }
    let mut end = 0.0;
    widths(this).iter().position(|w| {
        end += w;
        p.x < end
    }).filter(|&i| at(this, i as isize, false, |s| s.enabled))
}
extern "C-unwind" fn sg_down(this: Id, _: Sel, event: Id) {
    if view(this).is_some_and(|v| v.enabled) {
        let i = under(this, event);
        segments(this, |s| s.pressed = i);
        redraw(this);
    }
}
extern "C-unwind" fn sg_up(this: Id, _: Sel, event: Id) {
    let pressed = segments(this, |s| s.pressed.take());
    redraw(this);
    let (Some(i), Some(v)) = (pressed.filter(|_| under(this, event) == pressed), view(this)) else { return };
    match number(this, "trackingMode") {
        MOMENTARY => segments(this, |s| s.last = i as isize),
        ANY => select(this, i as isize, !at(this, i as isize, false, |s| s.selected)),
        _ => select(this, i as isize, true),
    }
    let m = at(this, i as isize, NIL, |s| s.menu.get());
    if !m.is_null() && v.action_sel == 0 {
        let x: f64 = widths(this)[..i].iter().sum();
        crate::menus::open_at(m, NIL, CGPoint { x, y: v.frame.size.height + 2.0 }, this, 0.0);
    }
    crate::bindings::act(this, v.action_sel, v.target);
}
extern "C-unwind" fn sg_size(this: Id, _: Sel) -> CGSize {
    let (f, _) = font(this);
    let wide = segments(this, |s| s.all.clone()).iter().map(|s| {
        let image = image_size(s.image.get()).width;
        let label = CTLine::new(&s.label, f.clone(), None).measure_width().ceil();
        if s.width > 0.0 { s.width } else { label + image + if label > 0.0 && image > 0.0 { 4.0 } else { 0.0 } + 18.0 }
    }).sum();
    CGSize { width: wide, height: HEIGHTS[number(this, "controlSize").min(4)] }
}
extern "C-unwind" fn sg_count(this: Id, _: Sel) -> isize {
    segments(this, |s| s.all.len() as isize)
}
extern "C-unwind" fn sg_set_count(this: Id, _: Sel, n: isize) {
    segments(this, |s| {
        if s.all.is_empty() {
            s.last = -1;
        }
        s.all.resize_with(n.clamp(0, 2048) as usize, Segment::default)
    });
    redraw(this);
}
extern "C-unwind" fn sg_selected(this: Id, _: Sel) -> isize {
    let momentary = number(this, "trackingMode") == MOMENTARY;
    segments(this, |s| {
        let on = |i: isize| usize::try_from(i).ok().and_then(|i| s.all.get(i)).is_some_and(|x| x.selected);
        if momentary || on(s.last) { s.last } else { s.all.iter().position(|x| x.selected).map_or(-1, |i| i as isize) }
    })
}
extern "C-unwind" fn sg_select(this: Id, _: Sel, i: isize) {
    if i < 0 {
        segments(this, |s| s.all.iter_mut().for_each(|x| x.selected = false));
    }
    select(this, i, true);
}
extern "C-unwind" fn sg_set_selected(this: Id, _: Sel, on: bool, i: isize) {
    select(this, i, on);
}
extern "C-unwind" fn sg_is_selected(this: Id, _: Sel, i: isize) -> bool {
    at(this, i, false, |s| s.selected)
}
extern "C-unwind" fn sg_select_tag(this: Id, _: Sel, tag: isize) -> bool {
    let i = segments(this, |s| s.all.iter().position(|x| x.tag == tag));
    if let Some(i) = i {
        select(this, i as isize, true);
    }
    i.is_some()
}
extern "C-unwind" fn sg_label(this: Id, _: Sel, i: isize) -> Id {
    text(&at(this, i, String::new(), |s| s.label.clone()))
}
extern "C-unwind" fn sg_set_label(this: Id, _: Sel, l: Id, i: isize) {
    let l = string(l).unwrap_or_default();
    alter(this, i, |s| s.label = l);
}
extern "C-unwind" fn sg_image(this: Id, _: Sel, i: isize) -> Id {
    at(this, i, NIL, |s| s.image.get())
}
extern "C-unwind" fn sg_set_image(this: Id, _: Sel, o: Id, i: isize) {
    alter(this, i, |s| s.image = Held::new(o));
}
extern "C-unwind" fn sg_menu(this: Id, _: Sel, i: isize) -> Id {
    at(this, i, NIL, |s| s.menu.get())
}
extern "C-unwind" fn sg_set_menu(this: Id, _: Sel, o: Id, i: isize) {
    alter(this, i, |s| s.menu = Held::new(o));
}
extern "C-unwind" fn sg_tip(this: Id, _: Sel, i: isize) -> Id {
    at(this, i, NIL, |s| s.tip.get())
}
extern "C-unwind" fn sg_set_tip(this: Id, _: Sel, o: Id, i: isize) {
    alter(this, i, |s| s.tip = Held::new(o));
}
extern "C-unwind" fn sg_width(this: Id, _: Sel, i: isize) -> f64 {
    at(this, i, 0.0, |s| s.width)
}
extern "C-unwind" fn sg_set_width(this: Id, _: Sel, w: f64, i: isize) {
    alter(this, i, |s| s.width = w);
}
pub(crate) fn set_width(this: Id, w: f64, i: isize) {
    alter(this, i, |s| s.width = w);
}
extern "C-unwind" fn sg_tag(this: Id, _: Sel, i: isize) -> isize {
    at(this, i, 0, |s| s.tag)
}
extern "C-unwind" fn sg_set_tag(this: Id, _: Sel, t: isize, i: isize) {
    alter(this, i, |s| s.tag = t);
}
extern "C-unwind" fn sg_enabled(this: Id, _: Sel, i: isize) -> bool {
    at(this, i, false, |s| s.enabled)
}
extern "C-unwind" fn sg_set_enabled(this: Id, _: Sel, on: bool, i: isize) {
    alter(this, i, |s| s.enabled = on);
}
fn new_segments(c: Id, n: usize, mode: usize, target: Id, action: Sel) -> Id {
    let s = send(send(c, "alloc", &[]), "init", &[]);
    send(s, "setSegmentCount:", &[n]);
    send(s, "setTrackingMode:", &[mode]);
    send(s, "setTarget:", &[target as usize]);
    send(s, "setAction:", &[action as usize]);
    objc_autorelease(s)
}
extern "C-unwind" fn sg_with_labels(c: Id, _: Sel, labels: Id, mode: usize, target: Id, action: Sel) -> Id {
    let all = list(labels);
    let s = new_segments(c, all.len(), mode, target, action);
    all.into_iter().enumerate().for_each(|(i, l)| sg_set_label(s, std::ptr::null(), l, i as isize));
    send(s, "sizeToFit", &[]);
    s
}
extern "C-unwind" fn sg_with_images(c: Id, _: Sel, images: Id, mode: usize, target: Id, action: Sel) -> Id {
    let all = list(images);
    let s = new_segments(c, all.len(), mode, target, action);
    all.into_iter().enumerate().for_each(|(i, o)| sg_set_image(s, std::ptr::null(), o, i as isize));
    send(s, "sizeToFit", &[]);
    s
}

pub fn register() {
    use obuntu_abi_foundation::payload::{override_class_method, override_method};
    let replace = |c: Id, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    let b = class("NSPopUpButton");
    for (key, usual) in [("pullsDown", 0), ("autoenablesItems", 1), ("preferredEdge", 1), ("arrowPosition", 1), ("altersStateOfSelectedItem", 1), ("usesItemFromMenu", 1)] {
        props::property(b as *mut _, key, Kind::Int, None, usual);
    }
    override_class_method(b as *mut _, "popUpButtonWithMenu:target:action:", pp_with_menu as P);
    replace(b, &[
        ("initWithFrame:pullsDown:", pp_init as P),
        ("menu", pp_menu as P),
        ("setMenu:", pp_set_menu as P),
        ("addItemWithTitle:", pp_add as P),
        ("addItemsWithTitles:", pp_add_all as P),
        ("insertItemWithTitle:atIndex:", pp_insert as P),
        ("removeItemWithTitle:", pp_remove_titled as P),
        ("removeItemAtIndex:", pp_remove as P),
        ("removeAllItems", pp_remove_all as P),
        ("itemArray", pp_items as P),
        ("numberOfItems", pp_count as P),
        ("itemTitles", pp_titles as P),
        ("itemAtIndex:", pp_at as P),
        ("itemTitleAtIndex:", pp_title_at as P),
        ("lastItem", pp_last as P),
        ("itemWithTitle:", pp_titled as P),
        ("indexOfItem:", pp_index as P),
        ("indexOfItemWithTitle:", pp_index_titled as P),
        ("indexOfItemWithTag:", pp_index_tagged as P),
        ("indexOfItemWithRepresentedObject:", pp_index_for as P),
        ("indexOfSelectedItem", pp_chosen as P),
        ("selectedItem", pp_chosen_item as P),
        ("titleOfSelectedItem", pp_chosen_title as P),
        ("selectedTag", pp_chosen_tag as P),
        ("selectItemAtIndex:", pp_choose as P),
        ("selectItem:", pp_choose_item as P),
        ("selectItemWithTitle:", pp_choose_titled as P),
        ("selectItemWithTag:", pp_choose_tagged as P),
        ("setTitle:", pp_set_title as P),
        ("title", pp_title as P),
        ("synchronizeTitleAndSelectedItem", pp_show_chosen as P),
        ("drawRect:", pp_draw as P),
        ("intrinsicContentSize", pp_size as P),
        ("mouseDown:", pp_down as P),
        ("mouseUp:", pp_up as P),
        ("performClick:", pp_click as P),
    ]);
    let s = class("NSSegmentedControl");
    for (key, usual) in [("trackingMode", 0), ("segmentStyle", 0), ("segmentDistribution", 0)] {
        props::property(s as *mut _, key, Kind::Int, None, usual);
    }
    props::property(s as *mut _, "selectedSegmentBezelColor", Kind::Strong, None, 0);
    override_class_method(s as *mut _, "segmentedControlWithLabels:trackingMode:target:action:", sg_with_labels as P);
    override_class_method(s as *mut _, "segmentedControlWithImages:trackingMode:target:action:", sg_with_images as P);
    replace(s, &[
        ("segmentCount", sg_count as P),
        ("setSegmentCount:", sg_set_count as P),
        ("selectedSegment", sg_selected as P),
        ("indexOfSelectedItem", sg_selected as P),
        ("setSelectedSegment:", sg_select as P),
        ("setSelected:forSegment:", sg_set_selected as P),
        ("isSelectedForSegment:", sg_is_selected as P),
        ("selectSegmentWithTag:", sg_select_tag as P),
        ("labelForSegment:", sg_label as P),
        ("setLabel:forSegment:", sg_set_label as P),
        ("imageForSegment:", sg_image as P),
        ("setImage:forSegment:", sg_set_image as P),
        ("menuForSegment:", sg_menu as P),
        ("setMenu:forSegment:", sg_set_menu as P),
        ("toolTipForSegment:", sg_tip as P),
        ("setToolTip:forSegment:", sg_set_tip as P),
        ("widthForSegment:", sg_width as P),
        ("setWidth:forSegment:", sg_set_width as P),
        ("tagForSegment:", sg_tag as P),
        ("setTag:forSegment:", sg_set_tag as P),
        ("isEnabledForSegment:", sg_enabled as P),
        ("setEnabled:forSegment:", sg_set_enabled as P),
        ("drawRect:", sg_draw as P),
        ("mouseDown:", sg_down as P),
        ("mouseUp:", sg_up as P),
        ("intrinsicContentSize", sg_size as P),
    ]);
}
