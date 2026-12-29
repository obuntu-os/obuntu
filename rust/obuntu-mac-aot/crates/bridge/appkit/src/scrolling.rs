//! `NSScrollView`, `NSClipView` and `NSScroller`: a view larger than the room for it, seen
//! through a clip view whose bounds say which part, with scrollers that float over it.

use crate::controls::view;
use crate::drawing::{colour, context};
use crate::state::{store, view_is_flipped, ViewKind, ViewState};
use crate::views::{convert_rect, mark_window_of_view_dirty, set_view_frame, view_add_subview, view_bounds_rect};
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGPoint, CGRect, CGSize};

fn number(o: Id, message: &str) -> usize {
    send(o, message, &[]) as usize
}
fn yes(o: Id, message: &str) -> bool {
    asks(o, message, &[])
}
fn semantic(name: &str) -> [f32; 4] {
    colour(send(class("NSColor"), name, &[]))
}
fn real(o: Id, key: &'static str, usual: f64) -> f64 {
    f64::from_bits(props::load_or(o, key, usual.to_bits()))
}
fn part(o: Id, key: &'static str) -> Id {
    props::load(o, key) as Id
}
fn frame(o: Id) -> CGRect {
    view(o).map_or(CGRect::default(), |v| v.frame)
}
fn new_view(name: &str, r: CGRect) -> Id {
    let v = send(send(class(name), "alloc", &[]), "init", &[]);
    store().lock().unwrap().views.insert(v as usize, ViewState::new(ViewKind::Plain, r));
    objc_autorelease(v)
}
/// `NSEdgeInsets`: top, left, bottom, right.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Insets([f64; 4]);
#[derive(Default)]
struct Edges(Insets);
fn insets(o: Id) -> [f64; 4] {
    if part(o, "insets").is_null() { [0.0; 4] } else { with::<Edges, _>(part(o, "insets"), |e| e.0 .0) }
}
/// The room a clip view keeps at its edges: top, left, bottom, right.
pub(crate) fn insets_of(clip: Id) -> [f64; 4] {
    insets(clip)
}
fn set_insets(o: Id, v: Insets) {
    with::<Edges, _>(props::companion::<Edges>(o, "insets"), |e| e.0 = v);
}

// ---------------------------------------------------------------- NSClipView

fn document(clip: Id) -> Id {
    part(clip, "documentView")
}
/// Where the bounds may be: inside of the document, or at its beginning if that is smaller.
fn constrained(clip: Id, b: CGRect) -> CGRect {
    let d = document(clip);
    if d.is_null() {
        return b;
    }
    let (f, [top, left, bottom, right]) = (frame(d), insets(clip));
    let (before, after) = if view_is_flipped(clip as usize) { (top, bottom) } else { (bottom, top) };
    let within = |at: f64, long: f64, from: f64, whole: f64, end: bool| {
        let last = from + whole - long;
        // What is smaller than its room begins at its own beginning, which is on top.
        if last < from { if end { last } else { from } } else { at.clamp(from, last) }
    };
    let up = !view_is_flipped(clip as usize);
    let x = within(b.origin.x, b.size.width, f.origin.x - left, f.size.width + left + right, false);
    let y = within(b.origin.y, b.size.height, f.origin.y - before, f.size.height + before + after, up);
    CGRect { origin: CGPoint { x, y }, size: b.size }
}
/// The bounds the clip view's class allows, which may be the app's own.
fn allowed(clip: Id, b: CGRect) -> CGRect {
    let sel = intern_sel("constrainBoundsRect:");
    let f = class_getMethodImplementation(object_getClass(clip), sel) as usize;
    if f == 0 || f == cl_constrain as *const () as usize {
        return constrained(clip, b);
    }
    let r = obuntu_abi_darwin::guest_call::GuestRect { x: b.origin.x, y: b.origin.y, w: b.size.width, h: b.size.height };
    let r = obuntu_abi_darwin::guest_call::call_c_rect_for_rect(f, &[clip as u64, sel as u64], r);
    CGRect::new(r.x, r.y, r.w, r.h)
}
/// Moves the bounds; what follows them is told.
fn move_to(clip: Id, at: CGPoint) {
    let b = view_bounds_rect(clip as usize);
    if (b.origin.x - at.x).abs() < 0.001 && (b.origin.y - at.y).abs() < 0.001 {
        return;
    }
    let posts = store().lock().unwrap().views.get_mut(&(clip as usize)).is_some_and(|v| {
        v.bounds = Some(CGRect { origin: at, size: b.size });
        v.posts_bounds_changed_notifications
    });
    mark_window_of_view_dirty(clip as usize);
    if posts {
        notify("NSViewBoundsDidChangeNotification", clip, NIL);
    }
    crate::table::scrolled(document(clip));
    crate::collection::scrolled(document(clip));
}
fn scroll_view(o: Id) -> Id {
    let mut v = view(o).map_or(0, |v| v.superview);
    while v != 0 && !is_a(v as Id, "NSScrollView") {
        v = view(v as Id).map_or(0, |v| v.superview);
    }
    v as Id
}
fn owner(clip: Id) -> Id {
    let up = view(clip).map_or(0, |v| v.superview) as Id;
    if is_a(up, "NSScrollView") { up } else { NIL }
}
fn scroll_to(clip: Id, at: CGPoint) {
    let b = view_bounds_rect(clip as usize);
    let to = allowed(clip, CGRect { origin: at, size: b.size });
    move_to(clip, to.origin);
    let s = owner(clip);
    if !s.is_null() {
        send(s, "reflectScrolledClipView:", &[clip as usize]);
    }
}
pub(crate) fn scroll_clip_to(clip: Id, at: CGPoint) {
    scroll_to(clip, at);
}
extern "C-unwind" fn cl_document(this: Id, _: Sel) -> Id {
    document(this)
}
extern "C-unwind" fn cl_set_document(this: Id, _: Sel, d: Id) {
    let old = document(this);
    if old == d {
        return;
    }
    let center = send(class("NSNotificationCenter"), "defaultCenter", &[]);
    if !old.is_null() {
        send(center, "removeObserver:name:object:", &[this as usize, 0, old as usize]);
        send(old, "removeFromSuperview", &[]);
    }
    props::store(this, "documentView", Kind::Assign, d as u64);
    if !d.is_null() {
        view_add_subview(this, d);
        watch(this, d);
        let b = view_bounds_rect(this as usize);
        let [top, left, _, _] = insets(this);
        // The beginning of the document is shown first, respecting any content insets.
        let f = frame(d);
        let y = if view_is_flipped(this as usize) { f.origin.y - top } else { f.origin.y + f.size.height + top - b.size.height };
        scroll_to(this, CGPoint { x: f.origin.x - left, y });
    }
    retile(this);
}
/// Follows the document's size.
fn watch(clip: Id, d: Id) {
    let center = send(class("NSNotificationCenter"), "defaultCenter", &[]);
    objc_send_five(center, "addObserver:selector:name:object:", clip, intern_sel("viewFrameChanged:") as usize, text("NSViewFrameDidChangeNotification"), d);
}
fn objc_send_five(o: Id, m: &str, a: Id, sel: usize, name: Id, object: Id) {
    send(o, m, &[a as usize, sel, name as usize, object as usize]);
}
fn retile(clip: Id) {
    let s = owner(clip);
    if !s.is_null() {
        send(s, "tile", &[]);
        send(s, "reflectScrolledClipView:", &[clip as usize]);
    }
}
extern "C-unwind" fn cl_document_changed(this: Id, _: Sel, _: Id) {
    let b = view_bounds_rect(this as usize);
    scroll_to(this, b.origin);
    retile(this);
}
extern "C-unwind" fn cl_flipped(this: Id, _: Sel) -> bool {
    let d = document(this);
    !d.is_null() && view_is_flipped(d as usize)
}
extern "C-unwind" fn cl_constrain(this: Id, _: Sel, b: CGRect) -> CGRect {
    constrained(this, b)
}
extern "C-unwind" fn cl_scroll_to(this: Id, _: Sel, at: CGPoint) {
    move_to(this, at);
}
extern "C-unwind" fn cl_set_origin(this: Id, _: Sel, at: CGPoint) {
    move_to(this, at);
}
extern "C-unwind" fn cl_document_rect(this: Id, _: Sel) -> CGRect {
    let (d, b) = (frame(document(this)), view_bounds_rect(this as usize));
    CGRect::new(d.origin.x, d.origin.y, d.size.width.max(b.size.width), d.size.height.max(b.size.height))
}
fn seen(clip: Id) -> CGRect {
    let d = document(clip);
    if d.is_null() { CGRect::default() } else { convert_rect(view_bounds_rect(clip as usize), clip as usize, d as usize) }
}
extern "C-unwind" fn cl_seen(this: Id, _: Sel) -> CGRect {
    seen(this)
}
extern "C-unwind" fn set_edges(this: Id, _: Sel, v: Insets) {
    let apply_clip = |c: Id| {
        let [old_t, old_l, old_b, _] = insets(c);
        set_insets(c, v);
        let [new_t, new_l, new_b, _] = v.0;
        let b = view_bounds_rect(c as usize);
        let flip = view_is_flipped(c as usize);
        let (old_y, new_y) = if flip { (old_t, new_t) } else { (old_b, new_b) };
        let d = document(c);
        if is_a(d, "NSTextView") {
            crate::text_view::fit(d);
        }
        let f = frame(d);
        let at_left = (b.origin.x - (f.origin.x - old_l)).abs() < 1.0;
        let at_top = if flip {
            (b.origin.y - (f.origin.y - old_y)).abs() < 1.0
        } else {
            (b.origin.y - (f.origin.y + f.size.height + old_t - b.size.height)).abs() < 1.0
        };
        let nx = if at_left { f.origin.x - new_l } else { b.origin.x };
        let ny = if at_top {
            if flip { f.origin.y - new_y } else { f.origin.y + f.size.height + new_t - b.size.height }
        } else {
            b.origin.y
        };
        scroll_to(c, CGPoint { x: nx, y: ny });
    };
    if is_a(this, "NSScrollView") {
        set_insets(this, v);
        apply_clip(clip(this));
    } else if is_a(this, "NSClipView") {
        apply_clip(this);
    } else {
        set_insets(this, v);
    }
}
extern "C-unwind" fn edges(this: Id, _: Sel) -> Insets {
    Insets(insets(this))
}
extern "C-unwind" fn cl_draw(this: Id, _: Sel, _: CGRect) {
    let color = part(this, "backgroundColor");
    if let Some(c) = context().filter(|_| yes(this, "drawsBackground")) {
        c.gstate.fill_color = if color.is_null() { semantic("controlBackgroundColor") } else { colour(color) };
        c.fill_rect(view_bounds_rect(this as usize));
    }
}

// ---------------------------------------------------------------- NSScroller

/// How wide a scroller is, and its knob, which floats over what is scrolled.
const WIDTH: f64 = 14.0;
const THICK: f64 = 7.0;
const SHORTEST: f64 = 26.0;
fn upright(s: Id) -> bool {
    let f = frame(s).size;
    f.height >= f.width
}
/// Where the knob is along the scroller, and how long it is.
fn knob(s: Id) -> (f64, f64) {
    let f = frame(s).size;
    let long = (if upright(s) { f.height } else { f.width }) - 4.0;
    let size = (long * real(s, "knobProportion", 1.0).clamp(0.0, 1.0)).max(SHORTEST).min(long.max(0.0));
    (2.0 + (long - size) * real(s, "doubleValue", 0.0).clamp(0.0, 1.0), size)
}
extern "C-unwind" fn sr_draw(this: Id, _: Sel, _: CGRect) {
    let f = frame(this).size;
    let slot = CGRect::new(0.0, 0.0, f.width, f.height);
    // An app may have a method of its own for this.
    let sel = obuntu_abi_objc::selector::intern_sel("drawKnobSlotInRect:highlight:");
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(this), sel);
    let rect = [slot.origin.x, slot.origin.y, slot.size.width, slot.size.height].iter().flat_map(|v| v.to_le_bytes()).collect();
    obuntu_abi_foundation::invocation::call_typed(this, sel, imp, b"v@:{CGRect={CGPoint=dd}{CGSize=dd}}B", &[rect, vec![0]]);
    send(this, "drawKnob", &[]);
}
/// Scrollers that float show no slot; the others have a faint one.
extern "C-unwind" fn sr_draw_slot(this: Id, _: Sel, slot: CGRect, _highlight: bool) {
    let Some(c) = context().filter(|_| props::load(this, "scrollerStyle") as usize != OVERLAY) else { return };
    let mut color = semantic("labelColor");
    color[3] = 0.06;
    c.gstate.fill_color = color;
    c.fill_rect(slot);
}
/// `NSScrollerPart`.
const NO_PART: usize = 0;
const BEFORE: usize = 1;
const KNOB: usize = 2;
const AFTER: usize = 3;
const SLOT: usize = 6;
extern "C-unwind" fn sr_rect(this: Id, _: Sel, part: usize) -> CGRect {
    let f = frame(this).size;
    let all = if upright(this) { f.height } else { f.width };
    let (at, long) = knob(this);
    let moves = real(this, "knobProportion", 1.0) < 1.0;
    let (from, to) = match part {
        SLOT => (0.0, all),
        KNOB if moves => (at, at + long),
        BEFORE if moves => (0.0, at),
        AFTER if moves => (at + long, all),
        _ => return CGRect::default(),
    };
    if upright(this) { CGRect::new(0.0, from, f.width, to - from) } else { CGRect::new(from, 0.0, to - from, f.height) }
}
/// Which part is under a point of the window.
extern "C-unwind" fn sr_part(this: Id, s: Sel, p: CGPoint) -> usize {
    let p = crate::views::convert_point(p, 0, this as usize);
    [KNOB, BEFORE, AFTER, SLOT]
        .into_iter()
        .find(|&part| {
            let r = sr_rect(this, s, part);
            p.x >= r.origin.x && p.y >= r.origin.y && p.x < r.origin.x + r.size.width && p.y < r.origin.y + r.size.height
        })
        .unwrap_or(NO_PART)
}
/// `NSUsableScrollerParts`: with something to scroll there is all of it.
extern "C-unwind" fn sr_usable(this: Id, _: Sel) -> usize {
    if real(this, "knobProportion", 1.0) < 1.0 { 2 } else { 0 }
}
extern "C-unwind" fn sr_draw_knob(this: Id, _: Sel) {
    let Some(c) = context().filter(|_| real(this, "knobProportion", 1.0) < 1.0) else { return };
    let f = frame(this).size;
    let (at, long) = knob(this);
    let held = props::load(this, "held") != 0;
    let mut color = semantic("labelColor");
    color[3] = if held { 0.6 } else { 0.35 };
    c.gstate.fill_color = color;
    let across = if upright(this) { f.width } else { f.height } - THICK - 2.0;
    c.fill_rounded_rect(if upright(this) { CGRect::new(across, at, THICK, long) } else { CGRect::new(at, across, long, THICK) }, THICK * 0.5);
}
fn along(s: Id, event: Id) -> f64 {
    let p = crate::indicators::pointer(s, event);
    if upright(s) { p.y } else { p.x }
}
extern "C-unwind" fn sr_down(this: Id, _: Sel, event: Id) {
    if real(this, "knobProportion", 1.0) >= 1.0 {
        return;
    }
    let (at, long) = knob(this);
    let p = along(this, event);
    // On the knob it is dragged from where it was taken; beside it, it comes there.
    let hold = if p >= at && p <= at + long { p - at } else { long * 0.5 };
    props::store(this, "held", Kind::Int, 1);
    props::store(this, "hold", Kind::Real, hold.to_bits());
    let s = scroll_view(this);
    notify("NSScrollViewWillStartLiveScrollNotification", s, NIL);
    sr_drag(this, std::ptr::null(), event);
}
extern "C-unwind" fn sr_drag(this: Id, _: Sel, event: Id) {
    if props::load(this, "held") == 0 {
        return;
    }
    let f = frame(this).size;
    let room = (if upright(this) { f.height } else { f.width }) - 4.0 - knob(this).1;
    let v = if room > 0.0 { ((along(this, event) - real(this, "hold", 0.0) - 2.0) / room).clamp(0.0, 1.0) } else { 0.0 };
    props::store(this, "doubleValue", Kind::Real, v.to_bits());
    let s = scroll_view(this);
    if !s.is_null() {
        follow(s, upright(this), v);
        notify("NSScrollViewDidLiveScrollNotification", s, NIL);
    }
    if let Some(v) = view(this).filter(|v| v.action_sel != 0) {
        send(this, "sendAction:to:", &[v.action_sel, v.target]);
    }
    mark_window_of_view_dirty(this as usize);
}
extern "C-unwind" fn sr_up(this: Id, _: Sel, _: Id) {
    props::store(this, "held", Kind::Int, 0);
    notify("NSScrollViewDidEndLiveScrollNotification", scroll_view(this), NIL);
    mark_window_of_view_dirty(this as usize);
}
extern "C-unwind" fn sr_value(this: Id, _: Sel) -> f64 {
    real(this, "doubleValue", 0.0)
}
extern "C-unwind" fn sr_float(this: Id, _: Sel) -> f32 {
    real(this, "doubleValue", 0.0) as f32
}
extern "C-unwind" fn sr_set_value(this: Id, _: Sel, v: f64) {
    props::store(this, "doubleValue", Kind::Real, v.clamp(0.0, 1.0).to_bits());
    mark_window_of_view_dirty(this as usize);
}
extern "C-unwind" fn sr_set_float(this: Id, s: Sel, v: f32) {
    sr_set_value(this, s, v as f64);
}
extern "C-unwind" fn sr_width(_: Id, _: Sel) -> f64 {
    WIDTH
}
extern "C-unwind" fn sr_width_for(_: Id, _: Sel, _size: usize, _style: isize) -> f64 {
    WIDTH
}
/// Scrollers float over what is scrolled.
const OVERLAY: usize = 1;
extern "C-unwind" fn sr_preferred(_: Id, _: Sel) -> usize {
    OVERLAY
}
/// What is not on the knob is for what is under the scroller.
extern "C-unwind" fn flipped(_: Id, _: Sel) -> bool {
    true
}

// ---------------------------------------------------------------- NSScrollView

fn clip(this: Id) -> Id {
    let there = part(this, "contentView");
    if !there.is_null() {
        return there;
    }
    let new = new_view("NSClipView", CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: frame(this).size });
    adopt_clip(this, new);
    new
}
fn adopt_clip(this: Id, c: Id) {
    let old = part(this, "contentView");
    let d = if old.is_null() { NIL } else { document(old) };
    props::store(this, "contentView", Kind::Assign, c as u64);
    if let Some(v) = store().lock().unwrap().views.get_mut(&(c as usize)) {
        v.clips_to_bounds = true;
        v.posts_bounds_changed_notifications = true;
    }
    if view(c).is_some_and(|v| v.superview != this as usize) {
        view_add_subview(this, c);
    }
    if !old.is_null() && old != c {
        if !d.is_null() && document(c).is_null() {
            cl_set_document(old, std::ptr::null(), NIL);
            cl_set_document(c, std::ptr::null(), d);
        }
        send(old, "removeFromSuperview", &[]);
    }
}
fn scroller(this: Id, vertical: bool) -> Id {
    let key = if vertical { "verticalScroller" } else { "horizontalScroller" };
    let there = part(this, key);
    if !there.is_null() {
        return there;
    }
    let has = if vertical { "hasVerticalScroller" } else { "hasHorizontalScroller" };
    if !yes(this, has) {
        return NIL;
    }
    let new = new_view("NSScroller", if vertical { CGRect::new(0.0, 0.0, WIDTH, 100.0) } else { CGRect::new(0.0, 0.0, 100.0, WIDTH) });
    props::store(this, key, Kind::Assign, new as u64);
    view_add_subview(this, new);
    new
}
/// The pieces fill the scroll view: what is scrolled has all of it, less a border.
extern "C-unwind" fn sv_tile(this: Id, _: Sel) {
    thread_local! {
        static TILING: std::cell::RefCell<std::collections::HashSet<usize>> = std::cell::RefCell::new(std::collections::HashSet::new());
    }
    if !TILING.with(|t| t.borrow_mut().insert(this as usize)) {
        return;
    }
    struct Guard(usize);
    impl Drop for Guard {
        fn drop(&mut self) {
            TILING.with(|t| {
                t.borrow_mut().remove(&self.0);
            });
        }
    }
    let _guard = Guard(this as usize);
    let c = clip(this);
    let s = frame(this).size;
    let line = if number(this, "borderType") == 0 { 0.0 } else { 1.0 };
    let (w, h) = ((s.width - 2.0 * line).max(0.0), (s.height - 2.0 * line).max(0.0));
    let (top, across) = header(this);
    let flip = view_is_flipped(this as usize);
    let y = |from_top: f64, tall: f64| if flip { from_top } else { s.height - from_top - tall };
    let room = CGRect::new(line, y(line + top, h - top), w, (h - top).max(0.0));
    if frame(c) != room {
        crate::views::change_view_frame(c, room);
        let doc = document(c);
        crate::table::seen_through_resized(doc);
        crate::collection::scrolled(doc);
        if is_a(doc, "NSTextView") {
            crate::text_view::fit(doc);
        }
        scroll_to(c, view_bounds_rect(c as usize).origin);
    }
    if !across.is_null() {
        set_view_frame(across, CGRect::new(line, y(line, top), w, top));
    }
    let (v, hz) = (scroller(this, true), scroller(this, false));
    if !v.is_null() {
        set_view_frame(v, CGRect::new(line + w - WIDTH, y(line + top, h - top - if hz.is_null() { 0.0 } else { WIDTH }), WIDTH, (h - top - if hz.is_null() { 0.0 } else { WIDTH }).max(0.0)));
    }
    if !hz.is_null() {
        set_view_frame(hz, CGRect::new(line, y(line + h - WIDTH, WIDTH), (w - if v.is_null() { 0.0 } else { WIDTH }).max(0.0), WIDTH));
    }
}
/// A view that stays on top of the document, such as a table's column titles.
fn header(this: Id) -> (f64, Id) {
    let d = document(clip(this));
    let h = if responds(d, "headerView") { send(d, "headerView", &[]) } else { NIL };
    if h.is_null() {
        return (0.0, NIL);
    }
    let around = part(this, "headerClip");
    let around = if around.is_null() {
        let new = new_view("NSClipView", CGRect::new(0.0, 0.0, 10.0, frame(h).size.height));
        props::store(this, "headerClip", Kind::Assign, new as u64);
        view_add_subview(this, new);
        if let Some(v) = store().lock().unwrap().views.get_mut(&(new as usize)) {
            v.clips_to_bounds = true;
        }
        new
    } else {
        around
    };
    if document(around) != h {
        cl_set_document(around, std::ptr::null(), h);
    }
    (frame(h).size.height, around)
}
/// Moves the document to where a scroller is.
fn follow(this: Id, vertical: bool, v: f64) {
    let c = clip(this);
    let (b, [top, left, bottom, right]) = (view_bounds_rect(c as usize), insets(c));
    let d = frame(document(c));
    let mut at = b.origin;
    if vertical {
        let spare = (d.size.height + top + bottom - b.size.height).max(0.0);
        at.y = if view_is_flipped(c as usize) { d.origin.y - top + spare * v } else { d.origin.y - bottom + spare * (1.0 - v) };
    } else {
        at.x = d.origin.x - left + (d.size.width + left + right - b.size.width).max(0.0) * v;
    }
    scroll_to(c, at);
}
/// Shows on the scrollers where the document is.
extern "C-unwind" fn sv_reflect(this: Id, _: Sel, c: Id) {
    if c != part(this, "contentView") {
        return;
    }
    let (b, [top, left, bottom, right]) = (view_bounds_rect(c as usize), insets(c));
    let d = frame(document(c));
    let turned = view_is_flipped(c as usize);
    let around = part(this, "headerClip");
    if !around.is_null() {
        move_to(around, CGPoint { x: b.origin.x, y: view_bounds_rect(around as usize).origin.y });
    }
    for (vertical, at, long, from, whole) in [
        (true, b.origin.y, b.size.height, d.origin.y - if turned { top } else { bottom }, d.size.height + top + bottom),
        (false, b.origin.x, b.size.width, d.origin.x - left, d.size.width + left + right),
    ] {
        let s = scroller(this, vertical);
        if s.is_null() || props::load(s, "held") != 0 {
            continue;
        }
        let spare = whole - long;
        let v = if spare > 0.5 { ((at - from) / spare).clamp(0.0, 1.0) } else { 0.0 };
        props::store(s, "doubleValue", Kind::Real, if vertical && !turned { 1.0 - v } else { v }.to_bits());
        props::store(s, "knobProportion", Kind::Real, if spare > 0.5 { long / whole } else { 1.0 }.to_bits());
        mark_window_of_view_dirty(s as usize);
    }
}
extern "C-unwind" fn sv_wheel(this: Id, _: Sel, event: Id) {
    let c = clip(this);
    let d = document(c);
    let delta = |m: &str| {
        let sel = intern_sel(m);
        let f = class_getMethodImplementation(object_getClass(event), sel) as usize;
        if f == 0 { 0.0 } else { obuntu_abi_darwin::guest_call::call_c_for_pair(f, &[event as u64, sel as u64], &[]).0 }
    };
    // A wheel counts lines, a touchpad points.
    let fine = yes(event, "hasPreciseScrollingDeltas");
    let by = |line: &'static str| if fine { 1.0 } else { real(this, line, 10.0).max(1.0) * 1.6 };
    let (mut dx, mut dy) = (delta("scrollingDeltaX") * by("horizontalLineScroll"), delta("scrollingDeltaY") * by("verticalLineScroll"));
    const SHIFT: usize = 1 << 17;
    if number(event, "modifierFlags") & SHIFT != 0 && dx == 0.0 {
        (dx, dy) = (dy, 0.0);
    }
    let b = view_bounds_rect(c as usize);
    let at = CGPoint { x: b.origin.x - dx, y: if view_is_flipped(c as usize) { b.origin.y - dy } else { b.origin.y + dy } };
    let to = if d.is_null() { b } else { allowed(c, CGRect { origin: at, size: b.size }) };
    if (to.origin.x - b.origin.x).abs() < 0.01 && (to.origin.y - b.origin.y).abs() < 0.01 {
        // With nowhere to go the view around it scrolls.
        let next = send(this, "nextResponder", &[]);
        if !next.is_null() {
            send(next, "scrollWheel:", &[event as usize]);
        }
        return;
    }
    notify("NSScrollViewWillStartLiveScrollNotification", this, NIL);
    scroll_to(c, at);
    notify("NSScrollViewDidLiveScrollNotification", this, NIL);
    notify("NSScrollViewDidEndLiveScrollNotification", this, NIL);
}
extern "C-unwind" fn sv_clip(this: Id, _: Sel) -> Id {
    clip(this)
}
extern "C-unwind" fn sv_set_clip(this: Id, s: Sel, c: Id) {
    if !c.is_null() {
        adopt_clip(this, c);
        sv_tile(this, s);
    }
}
extern "C-unwind" fn sv_document(this: Id, _: Sel) -> Id {
    document(clip(this))
}
extern "C-unwind" fn sv_set_document(this: Id, s: Sel, d: Id) {
    sv_tile(this, s);
    send(clip(this), "setDocumentView:", &[d as usize]);
}
fn set_has(this: Id, vertical: bool, on: bool) {
    let (has, key) = if vertical { ("hasVerticalScroller", "verticalScroller") } else { ("hasHorizontalScroller", "horizontalScroller") };
    props::store(this, has, Kind::Int, on as u64);
    let s = part(this, key);
    if !on && !s.is_null() {
        props::store(this, key, Kind::Assign, 0);
        send(s, "removeFromSuperview", &[]);
    }
    sv_tile(this, std::ptr::null());
    sv_reflect(this, std::ptr::null(), clip(this));
}
extern "C-unwind" fn sv_set_has_v(this: Id, _: Sel, on: bool) {
    set_has(this, true, on);
}
extern "C-unwind" fn sv_set_has_h(this: Id, _: Sel, on: bool) {
    set_has(this, false, on);
}
extern "C-unwind" fn sv_vertical(this: Id, _: Sel) -> Id {
    scroller(this, true)
}
extern "C-unwind" fn sv_horizontal(this: Id, _: Sel) -> Id {
    scroller(this, false)
}
fn set_scroller(this: Id, key: &'static str, s: Id) {
    let old = part(this, key);
    if old == s {
        return;
    }
    if !old.is_null() {
        send(old, "removeFromSuperview", &[]);
    }
    props::store(this, key, Kind::Assign, s as u64);
    if !s.is_null() {
        view_add_subview(this, s);
    }
    sv_tile(this, std::ptr::null());
}
extern "C-unwind" fn sv_set_vertical(this: Id, _: Sel, s: Id) {
    set_scroller(this, "verticalScroller", s);
}
extern "C-unwind" fn sv_set_horizontal(this: Id, _: Sel, s: Id) {
    set_scroller(this, "horizontalScroller", s);
}
extern "C-unwind" fn sv_content_size(this: Id, _: Sel) -> CGSize {
    frame(clip(this)).size
}
extern "C-unwind" fn sv_seen(this: Id, _: Sel) -> CGRect {
    seen(clip(this))
}
extern "C-unwind" fn sv_draws(this: Id, _: Sel) -> bool {
    yes(clip(this), "drawsBackground")
}
extern "C-unwind" fn sv_set_draws(this: Id, _: Sel, on: bool) {
    props::store(clip(this), "drawsBackground", Kind::Int, on as u64);
    mark_window_of_view_dirty(this as usize);
}
extern "C-unwind" fn sv_color(this: Id, _: Sel) -> Id {
    let c = part(clip(this), "backgroundColor");
    if c.is_null() { send(class("NSColor"), "controlBackgroundColor", &[]) } else { c }
}
extern "C-unwind" fn sv_set_color(this: Id, _: Sel, c: Id) {
    props::store(clip(this), "backgroundColor", Kind::Strong, c as u64);
    mark_window_of_view_dirty(this as usize);
}
extern "C-unwind" fn sv_draw(this: Id, _: Sel, _: CGRect) {
    if number(this, "borderType") == 0 {
        return;
    }
    if let Some(c) = context() {
        let s = frame(this).size;
        c.gstate.fill_color = semantic("separatorColor");
        for r in [CGRect::new(0.0, 0.0, s.width, 1.0), CGRect::new(0.0, s.height - 1.0, s.width, 1.0), CGRect::new(0.0, 0.0, 1.0, s.height), CGRect::new(s.width - 1.0, 0.0, 1.0, s.height)] {
            c.fill_rect(r);
        }
    }
}
extern "C-unwind" fn sv_layout(this: Id, s: Sel) {
    sv_tile(this, s);
    sv_reflect(this, s, clip(this));
}
extern "C-unwind" fn sv_flash(this: Id, _: Sel) {
    // They are always to be seen while there is more to see.
    mark_window_of_view_dirty(this as usize);
}
/// `magnification`: how many points of the clip view one of the document takes.
extern "C-unwind" fn sv_magnification(this: Id, _: Sel) -> f64 {
    let c = clip(this);
    let (f, b) = (frame(c).size, view_bounds_rect(c as usize).size);
    if b.width > 0.0 && f.width > 0.0 { f.width / b.width } else { 1.0 }
}
fn magnify(this: Id, to: f64, about: Option<CGPoint>) {
    let to = to.clamp(real(this, "minMagnification", 0.25), real(this, "maxMagnification", 4.0));
    let c = clip(this);
    let (f, b) = (frame(c).size, view_bounds_rect(c as usize));
    let size = CGSize { width: f.width / to, height: f.height / to };
    let p = about.unwrap_or(CGPoint { x: b.origin.x + b.size.width * 0.5, y: b.origin.y + b.size.height * 0.5 });
    // The point stays where it is on the screen.
    let keep = |p: f64, at: f64, old: f64, new: f64| p - (p - at) * if old > 0.0 { new / old } else { 1.0 };
    let r = CGRect { origin: CGPoint { x: keep(p.x, b.origin.x, b.size.width, size.width), y: keep(p.y, b.origin.y, b.size.height, size.height) }, size };
    if let Some(v) = store().lock().unwrap().views.get_mut(&(c as usize)) {
        v.bounds = Some(r);
    }
    notify("NSViewBoundsDidChangeNotification", c, NIL);
    scroll_to(c, r.origin);
    mark_window_of_view_dirty(this as usize);
}
extern "C-unwind" fn sv_magnify(this: Id, _: Sel, to: f64) {
    magnify(this, to, None);
}
extern "C-unwind" fn sv_magnify_at(this: Id, _: Sel, to: f64, about: CGPoint) {
    magnify(this, to, Some(about));
}

// ---------------------------------------------------------------- NSView

/// The clip view something is scrolled in.
fn clip_of(o: Id) -> Id {
    let mut v = o as usize;
    while v != 0 && !is_a(v as Id, "NSClipView") {
        v = view(v as Id).map_or(0, |v| v.superview);
    }
    v as Id
}
extern "C-unwind" fn v_enclosing(this: Id, _: Sel) -> Id {
    scroll_view(this)
}
extern "C-unwind" fn v_scroll_point(this: Id, _: Sel, p: CGPoint) {
    let c = clip_of(this);
    if !c.is_null() {
        scroll_to(c, crate::views::convert_point(p, this as usize, c as usize));
    }
}
extern "C-unwind" fn v_scroll_rect(this: Id, _: Sel, r: CGRect) -> bool {
    let c = clip_of(this);
    if c.is_null() {
        return false;
    }
    let (r, b) = (convert_rect(r, this as usize, c as usize), view_bounds_rect(c as usize));
    // As little as shows it; the beginning of what is too large.
    let along = |at: f64, long: f64, from: f64, room: f64| if from < at || long > room { from.min(at.max(from)) } else if from + long > at + room { from + long - room } else { at };
    let to = CGPoint { x: along(b.origin.x, r.size.width, r.origin.x, b.size.width), y: along(b.origin.y, r.size.height, r.origin.y, b.size.height) };
    scroll_to(c, to);
    let now = view_bounds_rect(c as usize).origin;
    (now.x, now.y) != (b.origin.x, b.origin.y)
}
pub(crate) fn visible(v: Id) -> CGRect {
    v_visible(v, std::ptr::null())
}
/// The part of a view that nothing it is in cuts off.
extern "C-unwind" fn v_visible(this: Id, _: Sel) -> CGRect {
    let mut r = view_bounds_rect(this as usize);
    let mut up = view(this).map_or(0, |v| v.superview);
    while up != 0 {
        let Some(v) = view(up as Id) else { break };
        if v.clips_to_bounds || v.superview == 0 {
            let o = convert_rect(view_bounds_rect(up), up, this as usize);
            let (x, y) = (r.origin.x.max(o.origin.x), r.origin.y.max(o.origin.y));
            let (right, far) = ((r.origin.x + r.size.width).min(o.origin.x + o.size.width), (r.origin.y + r.size.height).min(o.origin.y + o.size.height));
            r = CGRect::new(x, y, (right - x).max(0.0), (far - y).max(0.0));
        }
        up = v.superview;
    }
    if r.size.width <= 0.0 || r.size.height <= 0.0 { CGRect::default() } else { r }
}
extern "C-unwind" fn v_autoscroll(this: Id, _: Sel, event: Id) -> bool {
    let p = crate::indicators::pointer(this, event);
    let seen = v_visible(this, std::ptr::null());
    let inside = p.x >= seen.origin.x && p.y >= seen.origin.y && p.x < seen.origin.x + seen.size.width && p.y < seen.origin.y + seen.size.height;
    !inside && v_scroll_rect(this, std::ptr::null(), CGRect::new(p.x, p.y, 1.0, 1.0))
}

/// The pieces of a scroll view in an interface file.
pub(crate) fn from_nib(archive: &crate::nib::NibArchive<'_>, known: &std::collections::HashMap<usize, Id>) {
    let find = |i: usize, key: &str| archive.resolve_obj_field(i, key).and_then(|o| known.get(&o).copied()).unwrap_or(NIL);
    for (&i, &c) in known.iter().filter(|(_, v)| is_a(**v, "NSClipView")) {
        let d = find(i, "NSDocView");
        if !d.is_null() {
            props::store(c, "documentView", Kind::Assign, d as u64);
            watch(c, d);
        }
        // `NScvFlags`: it has no background of its own when the third bit is not set.
        const DRAWS: i64 = 4;
        let draws = archive.resolve_int_field(i, "NScvFlags").is_some_and(|f| f & DRAWS != 0);
        props::store(c, "drawsBackground", Kind::Int, draws as u64);
    }
    for (&i, &s) in known.iter().filter(|(_, v)| is_a(**v, "NSScrollView")) {
        let c = find(i, "NSContentView");
        if c.is_null() {
            continue;
        }
        for (key, name) in [("verticalScroller", "NSVScroller"), ("horizontalScroller", "NSHScroller")] {
            let r = find(i, name);
            props::store(s, key, Kind::Assign, r as u64);
        }
        let flags = archive.resolve_int_field(i, "NSsFlags").unwrap_or(0);
        for (key, on) in [("borderType", flags & 3), ("hasVerticalScroller", flags >> 4 & 1), ("hasHorizontalScroller", flags >> 5 & 1), ("autohidesScrollers", flags >> 9 & 1)] {
            props::store(s, key, Kind::Int, on as u64);
        }
        for (key, on) in [("verticalScroller", flags >> 4 & 1), ("horizontalScroller", flags >> 5 & 1)] {
            let r = part(s, key);
            if on == 0 && !r.is_null() {
                props::store(s, key, Kind::Assign, 0);
                send(r, "removeFromSuperview", &[]);
            } else if let Some(v) = store().lock().unwrap().views.get_mut(&(r as usize)) {
                // They are hidden in files where they were not needed when it was saved.
                v.hidden = false;
            }
        }
        for (key, usual) in [("minMagnification", 0.25), ("maxMagnification", 4.0)] {
            let name = if key.starts_with("min") { "NSMinMagnification" } else { "NSMaxMagnification" };
            props::store(s, key, Kind::Real, archive.resolve_real_field(i, name).unwrap_or(usual).to_bits());
        }
        let edges: Vec<f64> = archive.resolve_string_field(i, "NSContentInsets").unwrap_or_default().trim_matches(['{', '}']).split(',').filter_map(|n| n.trim().parse().ok()).collect();
        if let [t, l, b, r] = edges[..] {
            set_insets(s, Insets([t, l, b, r]));
            set_insets(c, Insets([t, l, b, r]));
        }
        adopt_clip(s, c);
        send(s, "tile", &[]);
        let (d, b) = (frame(document(c)), view_bounds_rect(c as usize));
        let turned = view_is_flipped(c as usize);
        scroll_to(c, CGPoint { x: d.origin.x, y: if turned { d.origin.y - insets(c)[0] } else { d.origin.y + d.size.height - b.size.height } });
    }
}

pub fn register() {
    use obuntu_abi_foundation::payload::{override_class_method, override_method, subclass};
    let replace = |c: Id, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    let v = class("NSView");
    replace(v, &[
        ("enclosingScrollView", v_enclosing as P),
        ("scrollPoint:", v_scroll_point as P),
        ("scrollRectToVisible:", v_scroll_rect as P),
        ("visibleRect", v_visible as P),
        ("autoscroll:", v_autoscroll as P),
    ]);
    let c = subclass("NSClipView", "NSView");
    props::property(c as *mut _, "drawsBackground", Kind::Int, None, 1);
    props::property(c as *mut _, "copiesOnScroll", Kind::Int, None, 1);
    props::property(c as *mut _, "automaticallyAdjustsContentInsets", Kind::Int, None, 1);
    props::property(c as *mut _, "backgroundColor", Kind::Strong, None, 0);
    props::property(c as *mut _, "documentCursor", Kind::Strong, None, 0);
    replace(c, &[
        ("documentView", cl_document as P),
        ("setDocumentView:", cl_set_document as P),
        ("isFlipped", cl_flipped as P),
        ("constrainBoundsRect:", cl_constrain as P),
        ("scrollToPoint:", cl_scroll_to as P),
        ("setBoundsOrigin:", cl_set_origin as P),
        ("documentRect", cl_document_rect as P),
        ("documentVisibleRect", cl_seen as P),
        ("viewFrameChanged:", cl_document_changed as P),
        ("viewBoundsChanged:", cl_document_changed as P),
        ("contentInsets", edges as P),
        ("setContentInsets:", set_edges as P),
        ("drawRect:", cl_draw as P),
    ]);
    let r = subclass("NSScroller", "NSControl");
    for (key, usual) in [("scrollerStyle", OVERLAY as u64), ("knobStyle", 0), ("hitPart", 0)] {
        props::property(r as *mut _, key, Kind::Int, None, usual);
    }
    props::property(r as *mut _, "knobProportion", Kind::Real, None, 1f64.to_bits());
    replace(r, &[
        ("drawRect:", sr_draw as P),
        ("drawKnob", sr_draw_knob as P),
        ("drawKnobSlotInRect:highlight:", sr_draw_slot as P),
        ("rectForPart:", sr_rect as P),
        ("testPart:", sr_part as P),
        ("usableParts", sr_usable as P),
        ("isFlipped", flipped as P),
        ("mouseDown:", sr_down as P),
        ("mouseDragged:", sr_drag as P),
        ("mouseUp:", sr_up as P),
        ("doubleValue", sr_value as P),
        ("floatValue", sr_float as P),
        ("setDoubleValue:", sr_set_value as P),
        ("setFloatValue:", sr_set_float as P),
    ]);
    for (s, f) in [("scrollerWidth", sr_width as P), ("scrollerWidthForControlSize:scrollerStyle:", sr_width_for as P), ("preferredScrollerStyle", sr_preferred as P), ("isCompatibleWithOverlayScrollers", flipped as P)] {
        override_class_method(r as *mut _, s, f);
    }
    let s = class("NSScrollView");
    for (key, usual) in [("borderType", 0), ("hasVerticalScroller", 0), ("hasHorizontalScroller", 0), ("autohidesScrollers", 0), ("scrollerStyle", OVERLAY as u64), ("scrollerKnobStyle", 0), ("automaticallyAdjustsContentInsets", 1), ("allowsMagnification", 0), ("scrollsDynamically", 1), ("usesPredominantAxisScrolling", 1), ("horizontalScrollElasticity", 0), ("verticalScrollElasticity", 0), ("hasVerticalRuler", 0), ("hasHorizontalRuler", 0), ("rulersVisible", 0), ("findBarPosition", 0)] {
        props::property(s as *mut _, key, Kind::Int, None, usual);
    }
    for (key, usual) in [("minMagnification", 0.25f64), ("maxMagnification", 4.0), ("verticalLineScroll", 10.0), ("horizontalLineScroll", 10.0), ("verticalPageScroll", 10.0), ("horizontalPageScroll", 10.0), ("lineScroll", 10.0), ("pageScroll", 10.0)] {
        props::property(s as *mut _, key, Kind::Real, None, usual.to_bits());
    }
    for key in ["verticalRulerView", "horizontalRulerView", "findBarView"] {
        props::property(s as *mut _, key, Kind::Strong, None, 0);
    }
    replace(s, &[
        ("contentView", sv_clip as P),
        ("setContentView:", sv_set_clip as P),
        ("documentView", sv_document as P),
        ("setDocumentView:", sv_set_document as P),
        ("documentVisibleRect", sv_seen as P),
        ("contentSize", sv_content_size as P),
        ("setHasVerticalScroller:", sv_set_has_v as P),
        ("setHasHorizontalScroller:", sv_set_has_h as P),
        ("verticalScroller", sv_vertical as P),
        ("setVerticalScroller:", sv_set_vertical as P),
        ("horizontalScroller", sv_horizontal as P),
        ("setHorizontalScroller:", sv_set_horizontal as P),
        ("drawsBackground", sv_draws as P),
        ("setDrawsBackground:", sv_set_draws as P),
        ("backgroundColor", sv_color as P),
        ("setBackgroundColor:", sv_set_color as P),
        ("contentInsets", edges as P),
        ("setContentInsets:", set_edges as P),
        ("tile", sv_tile as P),
        ("layout", sv_layout as P),
        ("reflectScrolledClipView:", sv_reflect as P),
        ("scrollWheel:", sv_wheel as P),
        ("flashScrollers", sv_flash as P),
        ("isFlipped", flipped as P),
        ("drawRect:", sv_draw as P),
        ("magnification", sv_magnification as P),
        ("setMagnification:", sv_magnify as P),
        ("setMagnification:centeredAtPoint:", sv_magnify_at as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::make_view_with_frame;

    fn scroller_of(w: f64, h: f64, tall: f64) -> (Id, Id) {
        crate::init_appkit_classes();
        let s = new_view("NSScrollView", CGRect::new(0.0, 0.0, w, h));
        send(s, "setHasVerticalScroller:", &[1]);
        let d = make_view_with_frame(CGRect::new(0.0, 0.0, w, tall));
        send(s, "setDocumentView:", &[d as usize]);
        objc_retain(s);
        (s, d)
    }

    #[test]
    fn a_document_is_shown_from_its_top_and_scrolls_no_further_than_its_ends() {
        let (s, d) = scroller_of(100.0, 50.0, 200.0);
        let at = || view_bounds_rect(clip(s) as usize).origin.y;
        assert_eq!(at(), 150.0, "it counts up from its foot, and its top is seen");
        let bar = scroller(s, true);
        assert_eq!((real(bar, "doubleValue", 9.0), real(bar, "knobProportion", 9.0)), (0.0, 0.25));
        scroll_to(clip(s), CGPoint { x: 0.0, y: -40.0 });
        assert_eq!((at(), real(bar, "doubleValue", 9.0)), (0.0, 1.0));
        follow(s, true, 0.5);
        assert_eq!(at(), 75.0);
        assert!(v_scroll_rect(d, std::ptr::null(), CGRect::new(0.0, 190.0, 10.0, 10.0)));
        assert_eq!(at(), 150.0);
        assert!(!v_scroll_rect(d, std::ptr::null(), CGRect::new(0.0, 160.0, 10.0, 10.0)), "it is in sight already");
        assert_eq!(v_visible(d, std::ptr::null()), CGRect::new(0.0, 150.0, 100.0, 50.0));
        assert_eq!(scroll_view(d), s);
        // A document that shrinks takes the view with it.
        set_view_frame(d, CGRect::new(0.0, 0.0, 100.0, 60.0));
        assert_eq!((at(), real(bar, "knobProportion", 9.0)), (10.0, 50.0 / 60.0));
    }

    #[test]
    fn magnifying_keeps_a_point_in_place() {
        let (s, _) = scroller_of(100.0, 50.0, 200.0);
        magnify(s, 2.0, Some(CGPoint { x: 50.0, y: 175.0 }));
        assert_eq!(sv_magnification(s, std::ptr::null()), 2.0);
        assert_eq!(view_bounds_rect(clip(s) as usize), CGRect::new(25.0, 162.5, 50.0, 25.0));
    }

    #[test]
    fn tile_invokes_clip_view_set_frame_override_and_fits_text_view() {
        use obuntu_abi_objc::runtime::{class_addMethod, objc_allocateClassPair, objc_registerClassPair};
        crate::init_appkit_classes();

        extern "C-unwind" fn inset_clip_set_frame(this: Id, _: Sel, r: CGRect) {
            let shrunk = CGRect::new(r.origin.x + 20.0, r.origin.y, (r.size.width - 40.0).max(0.0), r.size.height);
            set_view_frame(this, shrunk);
        }
        let base = class("NSClipView") as *const obuntu_abi_objc::runtime::ObjcClass;
        let sub = objc_allocateClassPair(base, c"ObuntuTestInsetClipView".as_ptr(), 0);
        class_addMethod(sub, intern_sel("setFrame:"), inset_clip_set_frame as *const std::ffi::c_void, std::ptr::null());
        objc_registerClassPair(sub);

        let s = new_view("NSScrollView", CGRect::new(0.0, 0.0, 200.0, 80.0));
        let custom_clip = send(send(sub as Id, "alloc", &[]), "init", &[]);
        store().lock().unwrap().views.insert(custom_clip as usize, ViewState::new(ViewKind::Plain, CGRect::new(0.0, 0.0, 10.0, 10.0)));
        send(s, "setContentView:", &[custom_clip as usize]);
        let tv = send(send(class("NSTextView"), "alloc", &[]), "init", &[]);
        send(tv, "setVerticallyResizable:", &[1]);
        send(s, "setDocumentView:", &[tv as usize]);
        send(s, "tile", &[]);

        let cf = frame(custom_clip);
        assert_eq!(cf.origin.x, 20.0);
        assert_eq!(cf.size.width, 160.0);
        let tf = frame(tv);
        assert_eq!(tf.size.width, 160.0);
        assert!(tf.size.height >= 80.0);
    }
}
