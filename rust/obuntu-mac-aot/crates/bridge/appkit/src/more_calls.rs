//! More of what windows, views, responders, the app and screens do.

use crate::window::windows;
use obuntu_abi_foundation::invocation::call_typed;
use obuntu_abi_foundation::payload::override_method;
use obuntu_abi_foundation::props::{self, bool_is_properties, properties, property, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGPoint, CGRect, CGSize};

const RECT: &[u8] = b"{CGRect={CGPoint=dd}{CGSize=dd}}";

fn replace(c: Id, all: &[(&str, P)]) {
    all.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
}
/// Sends a message that gives a rectangle.
pub(crate) fn rect_of(o: Id, m: &str) -> CGRect {
    let sel = intern_sel(m);
    let imp = if o.is_null() { std::ptr::null() } else { class_getMethodImplementation(object_getClass(o), sel) };
    if imp.is_null() {
        return CGRect::new(0.0, 0.0, 0.0, 0.0);
    }
    let b = call_typed(o, sel, imp, &[RECT, b"@:"].concat(), &[]);
    let n = |i: usize| f64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap());
    CGRect::new(n(0), n(1), n(2), n(3))
}
fn number(o: Id, m: &str) -> usize {
    send(o, m, &[]) as usize
}
fn said(r: CGRect) -> String {
    format!("{} {} {} {}", r.origin.x, r.origin.y, r.size.width, r.size.height)
}

fn mark(w: Id) {
    if let Some(w) = windows().lock().unwrap().get_mut(&(w as usize)) {
        w.dirty = true;
    }
}

// ---------------------------------------------------------------- Windows: where they were

const PLACE: &str = "NSWindow Frame ";
extern "C-unwind" fn saved_text(w: Id, _: Sel) -> Id {
    let (r, s) = (rect_of(w, "frame"), rect_of(send(w, "screen", &[]), "frame"));
    text(&format!("{} {}", said(r), said(s)))
}
extern "C-unwind" fn from_text(w: Id, _: Sel, t: Id) {
    let n: Vec<f64> = string(t).unwrap_or_default().split_whitespace().filter_map(|n| n.parse().ok()).collect();
    if let [x, y, width, height, ..] = n[..] {
        if width >= 1.0 && height >= 1.0 {
            crate::window::set_frame(w as usize, CGRect::new(x, y, width, height));
        }
    }
}
fn settings() -> Id {
    send(class("NSUserDefaults"), "standardUserDefaults", &[])
}
fn place_key(name: Id) -> Id {
    text(&format!("{PLACE}{}", string(name).unwrap_or_default()))
}
extern "C-unwind" fn save_frame(w: Id, s: Sel, name: Id) {
    send(settings(), "setObject:forKey:", &[saved_text(w, s) as usize, place_key(name) as usize]);
}
extern "C-unwind" fn use_frame(w: Id, s: Sel, name: Id) -> bool {
    let t = send(settings(), "stringForKey:", &[place_key(name) as usize]);
    if !t.is_null() {
        from_text(w, s, t);
    }
    !t.is_null()
}
extern "C-unwind" fn use_frame_force(w: Id, s: Sel, name: Id, _force: bool) -> bool {
    use_frame(w, s, name)
}
extern "C-unwind" fn forget_frame(_: Id, _: Sel, name: Id) {
    send(settings(), "removeObjectForKey:", &[place_key(name) as usize]);
}
extern "C-unwind" fn autosave_name(w: Id, _: Sel) -> Id {
    let n = props::load(w, "autosaveName") as Id;
    if n.is_null() { text("") } else { n }
}
/// From now on the window is where it was left under this name, and remembers where it goes.
extern "C-unwind" fn set_autosave_name(w: Id, s: Sel, name: Id) -> bool {
    let n = string(name).unwrap_or_default();
    let used = !n.is_empty() && windows().lock().unwrap().keys().any(|&o| o as Id != w && string(props::load(o as Id, "autosaveName") as Id).as_deref() == Some(&n));
    if used {
        return false;
    }
    props::store(w, "autosaveName", Kind::Copy, if n.is_empty() { 0 } else { name as u64 });
    if !n.is_empty() && !use_frame(w, s, name) {
        save_frame(w, s, name);
    }
    true
}
/// The window has moved or has another size.
pub(crate) fn placed(w: usize) {
    let n = props::load(w as Id, "autosaveName") as Id;
    if !n.is_null() {
        save_frame(w as Id, std::ptr::null(), n);
    }
}

// ---------------------------------------------------------------- Windows: how large

extern "C-unwind" fn zoom(w: Id, _: Sel, _: Id) {
    let on = !crate::window::large(w as usize).0;
    let d = send(w, "delegate", &[]);
    if responds(d, "windowShouldZoom:toFrame:") {
        let r = rect_of(send(w, "screen", &[]), "visibleFrame");
        let sel = intern_sel("windowShouldZoom:toFrame:");
        let b = [r.origin.x, r.origin.y, r.size.width, r.size.height].iter().flat_map(|v| v.to_le_bytes()).collect();
        let may = call_typed(d, sel, class_getMethodImplementation(object_getClass(d), sel), &[b"B@:@", RECT].concat(), &[(w as u64).to_le_bytes().to_vec(), b]);
        if may.first() == Some(&0) {
            return;
        }
    }
    crate::window::make_large(w as usize, on, false);
}
extern "C-unwind" fn put_away(w: Id, _: Sel, sender: Id) {
    const CAN_BE_PUT_AWAY: usize = 1 << 2;
    if number(w, "styleMask") & CAN_BE_PUT_AWAY != 0 {
        send(w, "miniaturize:", &[sender as usize]);
    }
}
extern "C-unwind" fn whole_screen(w: Id, _: Sel, _: Id) {
    const FULL: usize = 1 << 14;
    let on = !crate::window::large(w as usize).1;
    let (will, did, will_say, did_say) = if on {
        ("NSWindowWillEnterFullScreenNotification", "NSWindowDidEnterFullScreenNotification", "windowWillEnterFullScreen:", "windowDidEnterFullScreen:")
    } else {
        ("NSWindowWillExitFullScreenNotification", "NSWindowDidExitFullScreenNotification", "windowWillExitFullScreen:", "windowDidExitFullScreen:")
    };
    let d = send(w, "delegate", &[]);
    crate::state::post_notification_and_delegate(will, w, d, will_say);
    crate::window::make_large(w as usize, on, true);
    let style = number(w, "styleMask");
    send(w, "setStyleMask:", &[if on { style | FULL } else { style & !FULL }]);
    crate::state::post_notification_and_delegate(did, w, d, did_say);
}
extern "C-unwind" fn put_top_left(w: Id, _: Sel, at: CGPoint) {
    let r = rect_of(w, "frame");
    crate::window::set_frame(w as usize, CGRect::new(at.x, at.y - r.size.height, r.size.width, r.size.height));
}
/// Puts the window a little down and right of the last one, and says where the next goes.
extern "C-unwind" fn cascade(w: Id, s: Sel, from: CGPoint) -> CGPoint {
    const STEP: f64 = 22.0;
    let r = rect_of(w, "frame");
    let from = if from.x == 0.0 && from.y == 0.0 { CGPoint { x: r.origin.x, y: r.origin.y + r.size.height } } else { from };
    put_top_left(w, s, from);
    CGPoint { x: from.x + STEP, y: from.y - STEP }
}
extern "C-unwind" fn constrain(_: Id, _: Sel, r: CGRect, screen: Id) -> CGRect {
    if screen.is_null() {
        return r;
    }
    // Its top edge stays where it can be reached.
    let v = rect_of(screen, "visibleFrame");
    let top = v.origin.y + v.size.height;
    CGRect::new(r.origin.x, if r.origin.y + r.size.height > top { top - r.size.height } else { r.origin.y }, r.size.width, r.size.height)
}
extern "C-unwind" fn resize_time(_: Id, _: Sel, _: CGRect) -> f64 {
    0.2
}
macro_rules! sizes {
    ($($get:ident $set:ident $w:literal $h:literal $usual:expr),*) => {$(
        extern "C-unwind" fn $get(o: Id, _: Sel) -> CGSize {
            CGSize { width: f64::from_bits(props::load_or(o, $w, f64::to_bits($usual))), height: f64::from_bits(props::load_or(o, $h, f64::to_bits($usual))) }
        }
        extern "C-unwind" fn $set(o: Id, _: Sel, s: CGSize) {
            props::store(o, $w, Kind::Real, s.width.to_bits());
            props::store(o, $h, Kind::Real, s.height.to_bits());
        }
    )*};
}
sizes!(steps set_steps "resizeStepX" "resizeStepY" 1.0, ratio set_ratio "ratioX" "ratioY" 0.0);

// ---------------------------------------------------------------- Windows: the rest

extern "C-unwind" fn pointer_in(w: Id, _: Sel) -> CGPoint {
    let at = crate::input::pointer_position();
    let r = rect_of(w, "frame");
    CGPoint { x: at.x - r.origin.x, y: at.y - r.origin.y }
}
extern "C-unwind" fn button_for(_: Id, _: Sel, which: usize, style: usize) -> Id {
    // One like those of a window that has it.
    let w = crate::window::create_window_for_class(std::ptr::null(), "", CGRect::new(0.0, 0.0, 100.0, 100.0), style) as Id;
    let b = send(w, "standardWindowButton:", &[which]);
    if b.is_null() { b } else { objc_autorelease(objc_retain(b)) }
}
extern "C-unwind" fn title_of_file(w: Id, _: Sel, path: Id) {
    let name = send(path, "lastPathComponent", &[]);
    send(w, "setTitle:", &[if name.is_null() { text("") } else { name } as usize]);
    send(w, "setRepresentedFilename:", &[path as usize]);
}
extern "C-unwind" fn redraw(w: Id, _: Sel, on: bool) {
    if on {
        mark(w);
    }
}
extern "C-unwind" fn needs(w: Id, _: Sel) -> bool {
    windows().lock().unwrap().get(&(w as usize)).is_some_and(|w| w.dirty)
}
extern "C-unwind" fn redraw_all(w: Id, _: Sel) {
    mark(w);
}
extern "C-unwind" fn to_app_next(_: Id, _: Sel, mask: usize) -> Id {
    let until = send(class("NSDate"), "distantFuture", &[]);
    send(crate::app::shared_application(), "nextEventMatchingMask:untilDate:inMode:dequeue:", &[mask, until as usize, text("kCFRunLoopDefaultMode") as usize, 1])
}
extern "C-unwind" fn to_app_next_until(_: Id, _: Sel, mask: usize, until: Id, mode: Id, take: bool) -> Id {
    send(crate::app::shared_application(), "nextEventMatchingMask:untilDate:inMode:dequeue:", &[mask, until as usize, mode as usize, take as usize])
}
extern "C-unwind" fn to_app_discard(_: Id, _: Sel, mask: usize, before: Id) {
    send(crate::app::shared_application(), "discardEventsMatchingMask:beforeEvent:", &[mask, before as usize]);
}
extern "C-unwind" fn to_app_post(_: Id, _: Sel, e: Id, first: bool) {
    send(crate::app::shared_application(), "postEvent:atStart:", &[e as usize, first as usize]);
}
extern "C-unwind" fn to_app_current(_: Id, _: Sel) -> Id {
    send(crate::app::shared_application(), "currentEvent", &[])
}
extern "C-unwind" fn update(w: Id, _: Sel) {
    crate::state::post_notification_and_delegate("NSWindowDidUpdateNotification", w, send(w, "delegate", &[]), "windowDidUpdate:");
}
extern "C-unwind" fn resizing_live(w: Id, _: Sel) -> bool {
    crate::window::window_in_live_resize(w as usize)
}
extern "C-unwind" fn to_screen(w: Id, _: Sel, p: CGPoint) -> CGPoint {
    let r = rect_of(w, "frame");
    CGPoint { x: p.x + r.origin.x, y: p.y + r.origin.y }
}
extern "C-unwind" fn from_screen(w: Id, _: Sel, p: CGPoint) -> CGPoint {
    let r = rect_of(w, "frame");
    CGPoint { x: p.x - r.origin.x, y: p.y - r.origin.y }
}
extern "C-unwind" fn rect_to_screen(w: Id, s: Sel, r: CGRect) -> CGRect {
    CGRect { origin: to_screen(w, s, r.origin), size: r.size }
}
extern "C-unwind" fn rect_from_screen(w: Id, s: Sel, r: CGRect) -> CGRect {
    CGRect { origin: from_screen(w, s, r.origin), size: r.size }
}
extern "C-unwind" fn wide_enough(_: Id, _: Sel, title: Id, _style: usize) -> f64 {
    // Room for the buttons at both sides of the title.
    const BUTTONS: f64 = 140.0;
    string(title).unwrap_or_default().chars().count() as f64 * 8.0 + BUTTONS
}
extern "C-unwind" fn children(w: Id, _: Sel) -> Id {
    let all: Vec<Id> = windows().lock().unwrap().iter().filter(|(_, c)| c.parent_window == w as usize).map(|(&c, _)| c as Id).collect();
    array(all)
}
extern "C-unwind" fn set_parent(w: Id, _: Sel, p: Id) {
    if let Some(c) = windows().lock().unwrap().get_mut(&(w as usize)) {
        c.parent_window = p as usize;
    }
}
extern "C-unwind" fn add_child(w: Id, s: Sel, c: Id, _order: isize) {
    set_parent(c, s, w);
    if asks(w, "isVisible", &[]) {
        send(c, "orderFront:", &[0]);
    }
}
extern "C-unwind" fn remove_child(_: Id, s: Sel, c: Id) {
    set_parent(c, s, NIL);
}
/// Hides what is only there while the app is used, or shows it again.
pub(crate) fn activity(active: bool) {
    let all: Vec<usize> = windows().lock().unwrap().iter().filter(|(_, w)| !w.closed).map(|(&w, _)| w).collect();
    for w in all.into_iter().map(|w| w as Id).filter(|&w| props::load(w, "hidesOnDeactivate") != 0) {
        if !active && asks(w, "isVisible", &[]) {
            props::store(w, "hiddenWhileAway", Kind::Int, 1);
            send(w, "orderOut:", &[0]);
        } else if active && props::load(w, "hiddenWhileAway") != 0 {
            props::store(w, "hiddenWhileAway", Kind::Int, 0);
            send(w, "orderFront:", &[0]);
        }
    }
}
/// Asks the window, then what stands behind it, for one that does something.
extern "C-unwind" fn try_perform(o: Id, _: Sel, what: Sel, with: Id) -> bool {
    let mut r = o;
    while !r.is_null() {
        if !class_getMethodImplementation(object_getClass(r), what).is_null() {
            obuntu_abi_objc::runtime::objc_msgSend(r, what, with as usize, 0, 0, 0);
            return true;
        }
        r = send(r, "nextResponder", &[]);
    }
    false
}

// ---------------------------------------------------------------- Views

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Insets(f64, f64, f64, f64);
extern "C-unwind" fn no_insets(_: Id, _: Sel) -> Insets {
    // Nothing of the screen or the window lies over a view here.
    Insets::default()
}
/// How much of a view is under its window's toolbar.
extern "C-unwind" fn safe_insets(v: Id, _: Sel) -> Insets {
    Insets(crate::toolbar::covers(v as usize), 0.0, 0.0, 0.0)
}
extern "C-unwind" fn safe_rect(v: Id, _: Sel) -> CGRect {
    let (b, over) = (crate::views::view_bounds_rect(v as usize), crate::toolbar::covers(v as usize));
    let top = if crate::state::view_is_flipped(v as usize) { over } else { 0.0 };
    CGRect::new(b.origin.x, b.origin.y + top, b.size.width, (b.size.height - over).max(0.0))
}
extern "C-unwind" fn own_bounds(v: Id, _: Sel) -> CGRect {
    rect_of(v, "bounds")
}
fn inside(v: Id) -> Vec<Id> {
    list(send(v, "subviews", &[]))
}
extern "C-unwind" fn with_tag(v: Id, s: Sel, tag: isize) -> Id {
    if number(v, "tag") as isize == tag {
        return v;
    }
    inside(v).into_iter().map(|c| with_tag(c, s, tag)).find(|c| !c.is_null()).unwrap_or(NIL)
}
extern "C-unwind" fn is_in(v: Id, _: Sel, other: Id) -> bool {
    let mut up = v;
    while !up.is_null() {
        if up == other {
            return true;
        }
        up = send(up, "superview", &[]);
    }
    false
}
extern "C-unwind" fn shared(v: Id, s: Sel, other: Id) -> Id {
    let mut up = v;
    while !up.is_null() && !is_in(other, s, up) {
        up = send(up, "superview", &[]);
    }
    up
}
extern "C-unwind" fn swap(v: Id, _: Sel, old: Id, new: Id) {
    if new.is_null() {
        return drop_view(old);
    }
    if old == new || send(old, "superview", &[]) != v {
        return;
    }
    const BELOW: usize = usize::MAX;
    let kept = Held::new(old);
    send(v, "addSubview:positioned:relativeTo:", &[new as usize, BELOW, old as usize]);
    drop_view(kept.get());
}
fn drop_view(v: Id) {
    send(v, "removeFromSuperview", &[]);
}
extern "C-unwind" fn set_inside(v: Id, _: Sel, all: Id) {
    let all: Vec<Held> = list(all).into_iter().map(Held::new).collect();
    for old in inside(v).into_iter().filter(|o| !all.iter().any(|a| a.get() == *o)) {
        drop_view(old);
    }
    all.iter().for_each(|a| {
        send(v, "addSubview:", &[a.get() as usize]);
    });
}
extern "C-unwind" fn remove_quietly(v: Id, _: Sel) {
    drop_view(v);
}
extern "C-unwind" fn needs_display(v: Id, _: Sel) -> bool {
    crate::state::store().lock().unwrap().views.get(&(v as usize)).is_some_and(|v| v.needs_display)
}
extern "C-unwind" fn show_part(v: Id, _: Sel, _: CGRect) {
    send(v, "display", &[]);
}
extern "C-unwind" fn can_draw(v: Id, _: Sel) -> bool {
    let w = send(v, "window", &[]);
    !w.is_null() && asks(w, "isVisible", &[]) && !asks(v, "isHiddenOrHasHiddenAncestor", &[])
}
/// All of a view is drawn each time.
extern "C-unwind" fn drawn_parts(v: Id, _: Sel, rects: *mut *const CGRect, n: *mut isize) {
    thread_local!(static KEPT: std::cell::Cell<CGRect> = const { std::cell::Cell::new(CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 0.0, height: 0.0 } }) });
    KEPT.with(|k| {
        k.set(rect_of(v, "bounds"));
        // SAFETY: places of the caller's; what is given stays until the next call.
        unsafe {
            if !rects.is_null() {
                *rects = k.as_ptr();
            }
            if !n.is_null() {
                *n = 1;
            }
        }
    });
}
extern "C-unwind" fn must_draw(v: Id, _: Sel, r: CGRect) -> bool {
    let b = rect_of(v, "bounds");
    r.origin.x < b.origin.x + b.size.width && b.origin.x < r.origin.x + r.size.width && r.origin.y < b.origin.y + b.size.height && b.origin.y < r.origin.y + r.size.height
}
extern "C-unwind" fn yes(_: Id, _: Sel) -> bool {
    true
}
extern "C-unwind" fn no(_: Id, _: Sel) -> bool {
    false
}
fn scale_of(o: Id) -> f64 {
    let w = if is_a(o, "NSView") { send(o, "window", &[]) } else { o };
    let s = if w.is_null() { 0.0 } else { asks_real(w, "backingScaleFactor") };
    if s > 0.0 { s } else { obuntu_bridge_wayland::window_scale() as f64 }
}
extern "C-unwind" fn to_pixels(v: Id, _: Sel, r: CGRect) -> CGRect {
    let s = scale_of(v);
    let (l, t) = ((r.origin.x * s).floor() / s, (r.origin.y * s).floor() / s);
    CGRect::new(l, t, ((r.origin.x + r.size.width) * s).ceil() / s - l, ((r.origin.y + r.size.height) * s).ceil() / s - t)
}
/// `NSAlignmentOptions`: each edge, or width and height, goes in, out or to the nearest pixel.
extern "C-unwind" fn aligned(v: Id, _: Sel, r: CGRect, options: u64) -> CGRect {
    let s = scale_of(v);
    let edge = |x: f64, low: u32, inward_up: bool| {
        let has = |b: u32| options >> (low + b) & 1 != 0;
        let x = x * s;
        let to = if has(0) { if inward_up { x.ceil() } else { x.floor() } } else if has(8) { if inward_up { x.floor() } else { x.ceil() } } else { x.round() };
        to / s
    };
    // In from bit 0, out from bit 8, nearest from bit 16; left, bottom, right, top.
    let (l, b, rr, t) = (edge(r.origin.x, 0, true), edge(r.origin.y, 1, true), edge(r.origin.x + r.size.width, 2, false), edge(r.origin.y + r.size.height, 3, false));
    CGRect::new(l, b, rr - l, t - b)
}
fn stretch(from: Id, to: Id, s: CGSize) -> CGSize {
    let r = crate::views::convert_rect(CGRect::new(0.0, 0.0, s.width, s.height), from as usize, to as usize);
    r.size
}
extern "C-unwind" fn size_from(v: Id, _: Sel, s: CGSize, other: Id) -> CGSize {
    stretch(other, v, s)
}
extern "C-unwind" fn size_to(v: Id, _: Sel, s: CGSize, other: Id) -> CGSize {
    stretch(v, other, s)
}
extern "C-unwind" fn point_to_pixels(v: Id, _: Sel, p: CGPoint) -> CGPoint {
    let s = scale_of(v);
    CGPoint { x: p.x * s, y: p.y * s }
}
extern "C-unwind" fn point_from_pixels(v: Id, _: Sel, p: CGPoint) -> CGPoint {
    let s = scale_of(v);
    CGPoint { x: p.x / s, y: p.y / s }
}
fn set_bounds(v: Id, r: CGRect) {
    let sel = intern_sel("setBounds:");
    let b = [r.origin.x, r.origin.y, r.size.width, r.size.height].iter().flat_map(|v| v.to_le_bytes()).collect();
    call_typed(v, sel, class_getMethodImplementation(object_getClass(v), sel), &[b"v@:", RECT].concat(), &[b]);
}
extern "C-unwind" fn set_bounds_origin(v: Id, _: Sel, p: CGPoint) {
    let b = rect_of(v, "bounds");
    set_bounds(v, CGRect { origin: p, size: b.size });
}
extern "C-unwind" fn set_bounds_size(v: Id, _: Sel, s: CGSize) {
    let b = rect_of(v, "bounds");
    set_bounds(v, CGRect { origin: b.origin, size: s });
}
extern "C-unwind" fn move_origin(v: Id, _: Sel, p: CGPoint) {
    let b = rect_of(v, "bounds");
    set_bounds(v, CGRect::new(b.origin.x - p.x, b.origin.y - p.y, b.size.width, b.size.height));
}
extern "C-unwind" fn scale_units(v: Id, _: Sel, s: CGSize) {
    let b = rect_of(v, "bounds");
    if s.width != 0.0 && s.height != 0.0 {
        set_bounds(v, CGRect::new(b.origin.x / s.width, b.origin.y / s.height, b.size.width / s.width, b.size.height / s.height));
    }
}
extern "C-unwind" fn is_scaled(v: Id, _: Sel) -> bool {
    let (b, f) = (rect_of(v, "bounds"), rect_of(v, "frame"));
    b.size.width != f.size.width.max(1.0) || b.size.height != f.size.height.max(1.0)
}
/// The old way to follow the pointer: a tracking area of which only the number is known.
extern "C-unwind" fn track(v: Id, _: Sel, r: CGRect, owner: Id, data: usize, _inside: bool) -> isize {
    const ENTERS: usize = 1;
    const ALWAYS: usize = 1 << 7;
    let sel = intern_sel("initWithRect:options:owner:userInfo:");
    let new = send(class("NSTrackingArea"), "alloc", &[]);
    let word = |w: usize| w.to_le_bytes().to_vec();
    let b = [r.origin.x, r.origin.y, r.size.width, r.size.height].iter().flat_map(|v| v.to_le_bytes()).collect();
    let made = call_typed(new, sel, class_getMethodImplementation(object_getClass(new), sel), &[b"@@:", RECT, b"Q@@"].concat(), &[b, word(ENTERS | ALWAYS), word(owner as usize), word(0)]);
    let a = u64::from_le_bytes(made.try_into().unwrap_or_default()) as Id;
    props::store(a, "trackingData", Kind::Int, data as u64);
    send(v, "addTrackingArea:", &[a as usize]);
    a as isize
}
extern "C-unwind" fn untrack(v: Id, _: Sel, a: isize) {
    if list(send(v, "trackingAreas", &[])).contains(&(a as Id)) {
        send(v, "removeTrackingArea:", &[a as usize]);
    }
}
extern "C-unwind" fn previous_key(v: Id, _: Sel) -> Id {
    let w = send(v, "window", &[]);
    fn find(at: Id, v: Id) -> Id {
        if send(at, "nextKeyView", &[]) == v {
            return at;
        }
        inside(at).into_iter().map(|c| find(c, v)).find(|c| !c.is_null()).unwrap_or(NIL)
    }
    let top = send(w, "contentView", &[]);
    if top.is_null() { NIL } else { find(top, v) }
}
extern "C-unwind" fn can_be_key(v: Id, _: Sel) -> bool {
    asks(v, "acceptsFirstResponder", &[]) && !asks(v, "isHiddenOrHasHiddenAncestor", &[]) && !send(v, "window", &[]).is_null() && (!responds(v, "isEnabled") || asks(v, "isEnabled", &[]))
}
fn walk_keys(v: Id, step: &str) -> Id {
    let mut n = send(v, step, &[]);
    for _ in 0..1000 {
        if n.is_null() || n == v {
            return NIL;
        }
        if asks(n, "canBecomeKeyView", &[]) {
            return n;
        }
        n = send(n, step, &[]);
    }
    NIL
}
extern "C-unwind" fn next_valid(v: Id, _: Sel) -> Id {
    walk_keys(v, "nextKeyView")
}
extern "C-unwind" fn previous_valid(v: Id, _: Sel) -> Id {
    walk_keys(v, "previousKeyView")
}
extern "C-unwind" fn opaque_above(v: Id, _: Sel) -> Id {
    let mut up = v;
    while !up.is_null() && !asks(up, "isOpaque", &[]) {
        up = send(up, "superview", &[]);
    }
    up
}
extern "C-unwind" fn dragged_types(v: Id, _: Sel) -> Id {
    let all = crate::state::store().lock().unwrap().views.get(&(v as usize)).map(|v| v.dragged_types.clone()).unwrap_or_default();
    array(all.iter().map(|t| text(t)).collect())
}
extern "C-unwind" fn nothing(_: Id, _: Sel) {}
extern "C-unwind" fn drag_window(v: Id, _: Sel) -> bool {
    !asks(v, "isOpaque", &[])
}
/// A picture of a view as it would be drawn now.
extern "C-unwind" fn bitmap_for(v: Id, _: Sel, r: CGRect) -> Id {
    let s = scale_of(v);
    let rep = send(class("NSBitmapImageRep"), "alloc", &[]);
    let word = |w: usize| w.to_le_bytes().to_vec();
    let sel = intern_sel("initWithBitmapDataPlanes:pixelsWide:pixelsHigh:bitsPerSample:samplesPerPixel:hasAlpha:isPlanar:colorSpaceName:bytesPerRow:bitsPerPixel:");
    let imp = class_getMethodImplementation(object_getClass(rep), sel);
    if imp.is_null() {
        return NIL;
    }
    let (w, h) = ((r.size.width * s).ceil() as usize, (r.size.height * s).ceil() as usize);
    let made = call_typed(rep, sel, imp, b"@@:^*qqqqBB@qq", &[word(0), word(w), word(h), word(8), word(4), vec![1], vec![0], word(text("NSCalibratedRGBColorSpace") as usize), word(0), word(0)]);
    let rep = u64::from_le_bytes(made.try_into().unwrap_or_default()) as Id;
    if rep.is_null() { rep } else { objc_autorelease(rep) }
}
extern "C-unwind" fn draw_into(v: Id, _: Sel, r: CGRect, rep: Id) {
    let gfx = class("NSGraphicsContext");
    let own = send(gfx, "graphicsContextWithBitmapImageRep:", &[rep as usize]);
    if own.is_null() {
        return;
    }
    let c = send(own, "CGContext", &[]).cast::<obuntu_bridge_cg::CGContext>();
    if c.is_null() {
        return;
    }
    // SAFETY: the context of the picture, which stays while it is drawn to.
    let c = unsafe { &mut *c };
    let (b, s) = (rect_of(v, "bounds"), scale_of(v));
    c.save_gstate();
    let was = c.get_ctm();
    c.concat_ctm(was.invert());
    c.scale_ctm(s, s);
    let flipped = crate::state::view_is_flipped(v as usize);
    let top = if flipped { r.origin.y - b.origin.y } else { b.origin.y + b.size.height - (r.origin.y + r.size.height) };
    c.translate_ctm(-(r.origin.x - b.origin.x), -top);
    crate::state::render_view_tree(v as usize, c);
    c.restore_gstate();
}
extern "C-unwind" fn direction(_: Id, _: Sel) -> isize {
    let l = send(send(class("NSLocale"), "currentLocale", &[]), "languageCode", &[]);
    const TO_THE_LEFT: isize = 2;
    (send(class("NSLocale"), "characterDirectionForLanguage:", &[l as usize]) as isize == TO_THE_LEFT) as isize
}

// ---------------------------------------------------------------- Whoever is asked first

/// An error on its way to the user may be changed by each it passes, up to the app.
extern "C-unwind" fn present_error(o: Id, _: Sel, e: Id) -> bool {
    let e = send(o, "willPresentError:", &[e as usize]);
    let next = send(o, "nextResponder", &[]);
    let app = crate::app::shared_application();
    let to = if next.is_null() && o != app { app } else { next };
    if !to.is_null() && o != app {
        return asks(to, "presentError:", &[e as usize]);
    }
    if e.is_null() {
        return false;
    }
    let a = send(class("NSAlert"), "alertWithError:", &[e as usize]);
    const FIRST: usize = 1000;
    let chosen = send(a, "runModal", &[]) as usize;
    let by = send(e, "recoveryAttempter", &[]);
    !by.is_null() && chosen >= FIRST && responds(by, "attemptRecoveryFromError:optionIndex:") && asks(by, "attemptRecoveryFromError:optionIndex:", &[e as usize, chosen - FIRST])
}
extern "C-unwind" fn app_will_present(o: Id, _: Sel, e: Id) -> Id {
    let d = send(o, "delegate", &[]);
    if responds(d, "application:willPresentError:") { send(d, "application:willPresentError:", &[o as usize, e as usize]) } else { e }
}
extern "C-unwind" fn present_error_for(o: Id, s: Sel, e: Id, _window: Id, delegate: Id, said: Sel, context: usize) {
    let recovered = present_error(o, s, e);
    if !delegate.is_null() && !said.is_null() {
        obuntu_abi_objc::runtime::objc_msgSend(delegate, said, recovered as usize, context, 0, 0);
    }
}
extern "C-unwind" fn as_it_is(_: Id, _: Sel, e: Id) -> Id {
    e
}
extern "C-unwind" fn no_responder(_: Id, _: Sel, what: Sel) {
    if what == intern_sel("keyDown:") {
        crate::extra_classes::beep();
    }
}
/// Passes a message on to whoever stands behind.
macro_rules! passed_on {
    ($($sel:literal)*) => {&[$(($sel, {
        extern "C-unwind" fn f(o: Id, _: Sel, a: usize) {
            let next = send(o, "nextResponder", &[]);
            if responds(next, $sel) {
                send(next, $sel, &[a]);
            }
        }
        f as P
    })),*]};
}
extern "C-unwind" fn requestor(o: Id, _: Sel, sends: Id, gets: Id) -> Id {
    let next = send(o, "nextResponder", &[]);
    if responds(next, "validRequestorForSendType:returnType:") { send(next, "validRequestorForSendType:returnType:", &[sends as usize, gets as usize]) } else { NIL }
}
extern "C-unwind" fn target_beyond(o: Id, _: Sel, what: Sel, sender: Id) -> Id {
    let next = send(o, "nextResponder", &[]);
    if next.is_null() {
        NIL
    } else if !class_getMethodImplementation(object_getClass(next), what).is_null() {
        next
    } else {
        send(next, "supplementalTargetForAction:sender:", &[what as usize, sender as usize])
    }
}
extern "C-unwind" fn may_be_first(_: Id, _: Sel, _who: Id, _event: Id) -> bool {
    true
}

// ---------------------------------------------------------------- The app

fn all_windows() -> Vec<Id> {
    list(send(crate::app::shared_application(), "windows", &[]))
}
extern "C-unwind" fn window_numbered(_: Id, _: Sel, n: isize) -> Id {
    all_windows().into_iter().find(|&w| number(w, "windowNumber") as isize == n).unwrap_or(NIL)
}
extern "C-unwind" fn each_window(app: Id, _: Sel, options: usize, block: Id) {
    const FRONT_TO_BACK: usize = 1;
    let mut stop = 0u8;
    let all = if options & FRONT_TO_BACK != 0 { list(send(app, "orderedWindows", &[])) } else { all_windows() };
    for w in all {
        call(block, &[w as u64, &raw mut stop as u64]);
        if stop != 0 {
            return;
        }
    }
}
extern "C-unwind" fn windows_perform(app: Id, _: Sel, what: Sel, in_order: bool) -> Id {
    let all = if in_order { list(send(app, "orderedWindows", &[])) } else { all_windows() };
    all.into_iter().find(|&w| !class_getMethodImplementation(object_getClass(w), what).is_null() && !obuntu_abi_objc::runtime::objc_msgSend(w, what, 0, 0, 0, 0).is_null()).unwrap_or(NIL)
}
extern "C-unwind" fn put_all_away(_: Id, _: Sel, sender: Id) {
    for w in all_windows().into_iter().filter(|&w| asks(w, "isVisible", &[])) {
        send(w, "performMiniaturize:", &[sender as usize]);
    }
}
extern "C-unwind" fn all_to_front(_: Id, _: Sel, _: Id) {
    for w in all_windows().into_iter().filter(|&w| asks(w, "isVisible", &[])) {
        send(w, "orderFront:", &[0]);
    }
}
extern "C-unwind" fn become_active(app: Id, _: Sel) {
    send(app, "activateIgnoringOtherApps:", &[1]);
}
extern "C-unwind" fn standard_about(app: Id, _: Sel, _: Id) {
    about(app, NIL);
}
extern "C-unwind" fn standard_about_with(app: Id, _: Sel, options: Id) {
    about(app, options);
}
/// The window about the app, from what its `Info.plist` and credits say.
fn about(_: Id, options: Id) {
    let bundle = send(class("NSBundle"), "mainBundle", &[]);
    let info = |k: &str| string(send(bundle, "objectForInfoDictionaryKey:", &[text(k) as usize])).filter(|s| !s.is_empty());
    let given = |k: &str| if options.is_null() { None } else { string(send(send(options, "objectForKey:", &[text(k) as usize]), "description", &[])).filter(|s| !s.is_empty()) };
    let name = given("ApplicationName").or_else(|| info("CFBundleDisplayName")).or_else(|| info("CFBundleName")).unwrap_or_default();
    let build = given("Version").or_else(|| info("CFBundleVersion"));
    let version = given("ApplicationVersion").or_else(|| info("CFBundleShortVersionString")).or(build.clone());
    let mut lines = Vec::new();
    if let Some(v) = version {
        lines.push(match build.filter(|b| *b != v) {
            Some(b) => format!("Version {v} ({b})"),
            None => format!("Version {v}"),
        });
    }
    let credits = if options.is_null() { NIL } else { send(options, "objectForKey:", &[text("Credits") as usize]) };
    let credits = string(if is_a(credits, "NSAttributedString") { send(credits, "string", &[]) } else { NIL }).or_else(|| {
        let p = string(send(bundle, "pathForResource:ofType:", &[text("Credits") as usize, text("rtf") as usize]))?;
        let d = send(class("NSData"), "dataWithContentsOfFile:", &[text(&p) as usize]);
        let a = send(send(class("NSAttributedString"), "alloc", &[]), "initWithRTF:documentAttributes:", &[d as usize, 0]);
        string(send(a, "string", &[]))
    });
    lines.extend(credits.map(|c| c.trim().to_owned()));
    lines.extend(given("Copyright").or_else(|| info("NSHumanReadableCopyright")));
    let a = objc_autorelease(send(send(class("NSAlert"), "alloc", &[]), "init", &[]));
    send(a, "setMessageText:", &[text(&name) as usize]);
    send(a, "setInformativeText:", &[text(&lines.join("\n\n")) as usize]);
    send(a, "runModal", &[]);
}
/// The menu of windows has a line for each.
fn window_items(app: Id) -> (Id, Vec<Id>) {
    let m = send(app, "windowsMenu", &[]);
    (m, list(send(m, "itemArray", &[])))
}
extern "C-unwind" fn add_window_item(app: Id, s: Sel, w: Id, title: Id, is_file: bool) {
    let (m, all) = window_items(app);
    if m.is_null() || asks(w, "isExcludedFromWindowsMenu", &[]) {
        return;
    }
    if all.iter().any(|&i| send(i, "target", &[]) == w) {
        return change_window_item(app, s, w, title, is_file);
    }
    let i = objc_autorelease(send(send(class("NSMenuItem"), "alloc", &[]), "initWithTitle:action:keyEquivalent:", &[title as usize, intern_sel("makeKeyAndOrderFront:") as usize, text("") as usize]));
    send(i, "setTarget:", &[w as usize]);
    send(m, "addItem:", &[i as usize]);
}
extern "C-unwind" fn change_window_item(app: Id, _: Sel, w: Id, title: Id, _is_file: bool) {
    for i in window_items(app).1.into_iter().filter(|&i| send(i, "target", &[]) == w) {
        send(i, "setTitle:", &[title as usize]);
    }
}
extern "C-unwind" fn remove_window_item(app: Id, _: Sel, w: Id) {
    let (m, all) = window_items(app);
    for i in all.into_iter().filter(|&i| send(i, "target", &[]) == w && send(i, "action", &[]) == intern_sel("makeKeyAndOrderFront:") as Id) {
        send(m, "removeItem:", &[i as usize]);
    }
}
extern "C-unwind" fn show_help(_: Id, _: Sel, _: Id) {
    let bundle = send(class("NSBundle"), "mainBundle", &[]);
    let name = |k: &str| send(bundle, "objectForInfoDictionaryKey:", &[text(k) as usize]);
    let (page, book) = (name("CFBundleHelpTOCFile"), name("CFBundleHelpBookFolder"));
    let folder = string(book).map(|b| if b.ends_with(".help") { format!("{b}/Contents/Resources/en.lproj") } else { b });
    let page = string(page).unwrap_or_else(|| "index.html".into());
    let base = string(send(bundle, "resourcePath", &[])).unwrap_or_default();
    let tried = [folder.as_ref().map(|f| format!("{base}/{f}/{page}")), folder.as_ref().map(|f| format!("{base}/en.lproj/{f}/{page}")), folder.as_ref().map(|f| format!("{base}/{f}/index.html"))];
    match tried.into_iter().flatten().find(|p| std::path::Path::new(p).is_file()) {
        Some(p) => {
            let u = send(class("NSURL"), "fileURLWithPath:", &[text(&p) as usize]);
            send(send(class("NSWorkspace"), "sharedWorkspace", &[]), "openURL:", &[u as usize]);
        }
        None => {
            let a = objc_autorelease(send(send(class("NSAlert"), "alloc", &[]), "init", &[]));
            let n = string(send(send(class("NSProcessInfo"), "processInfo", &[]), "processName", &[])).unwrap_or_default();
            send(a, "setMessageText:", &[text(&format!("Help isn’t available for {n}.")) as usize]);
            send(a, "runModal", &[]);
        }
    }
}

// ---------------------------------------------------------------- Screens and events

/// `NSWindowDepth` of what is drawn here: eight bits for each of three colours.
const DEPTH: i32 = 520;
extern "C-unwind" fn depth(_: Id, _: Sel) -> i32 {
    DEPTH
}
extern "C-unwind" fn depths(_: Id, _: Sel) -> *const i32 {
    static ALL: [i32; 2] = [DEPTH, 0];
    ALL.as_ptr()
}
extern "C-unwind" fn shows_gamut(_: Id, _: Sel, gamut: isize) -> bool {
    const SRGB: isize = 1;
    gamut == SRGB
}
extern "C-unwind" fn main_screen(c: Id, _: Sel) -> Id {
    send(c, "mainScreen", &[])
}
extern "C-unwind" fn display_number(s: Id, _: Sel) -> u32 {
    send(send(send(s, "deviceDescription", &[]), "objectForKey:", &[text("NSScreenNumber") as usize]), "unsignedIntValue", &[]) as usize as u32
}
fn screen_scaled(s: Id, r: CGRect, back: bool) -> CGRect {
    let k = asks_real(s, "backingScaleFactor").max(1.0);
    let k = if back { 1.0 / k } else { k };
    CGRect::new(r.origin.x * k, r.origin.y * k, r.size.width * k, r.size.height * k)
}
extern "C-unwind" fn screen_to_pixels(s: Id, _: Sel, r: CGRect) -> CGRect {
    screen_scaled(s, r, false)
}
extern "C-unwind" fn screen_from_pixels(s: Id, _: Sel, r: CGRect) -> CGRect {
    screen_scaled(s, r, true)
}
extern "C-unwind" fn no_rect(_: Id, _: Sel) -> CGRect {
    CGRect::new(0.0, 0.0, 0.0, 0.0)
}
/// What a mouse here does not say is as a Mac's says it for a plain mouse.
/// The application takes what it is told of a change nobody in it wants to know of; other objects
/// raise an error then.
extern "C-unwind" fn app_told(_: Id, _: Sel, _path: Id, _of: Id, _change: Id, _context: P) {}
extern "C-unwind" fn nothing_f64(_: Id, _: Sel) -> f64 {
    0.0
}
extern "C-unwind" fn nothing_isize(_: Id, _: Sel) -> isize {
    0
}
extern "C-unwind" fn nothing_bool(_: Id, _: Sel) -> bool {
    false
}
extern "C-unwind" fn nothing_f32(_: Id, _: Sel) -> f32 {
    0.0
}
extern "C-unwind" fn nothing_point(_: Id, _: Sel) -> CGPoint {
    CGPoint { x: 0.0, y: 0.0 }
}
extern "C-unwind" fn no_touches(_: Id, _: Sel) -> Id {
    send(class("NSSet"), "set", &[])
}
extern "C-unwind" fn no_touches_of(e: Id, s: Sel, _: usize, _: Id) -> Id {
    no_touches(e, s)
}
extern "C-unwind" fn no_touches_for(e: Id, s: Sel, _: Id) -> Id {
    no_touches(e, s)
}
extern "C-unwind" fn enter_exit(_: Id, _: Sel, kind: usize, at: CGPoint, flags: usize, when: f64, window: isize, _c: Id, _n: isize, tracking: isize, data: usize) -> Id {
    let e = crate::events::make_event(&crate::events::EventSpec { ty: kind, location: (at.x, at.y), modifier_flags: flags, timestamp: Some(when), window_number: window, window: window_numbered(NIL, std::ptr::null(), window) as usize, ..Default::default() });
    props::store(e, "trackingNumber", Kind::Int, tracking as u64);
    props::store(e, "userData", Kind::Int, data as u64);
    e
}
extern "C-unwind" fn event_as(e: Id, _: Sel, flags: usize) -> Id {
    const SHIFT: usize = 1 << 17;
    let plain = string(send(e, "charactersIgnoringModifiers", &[])).unwrap_or_default();
    text(&if flags & SHIFT != 0 { plain.to_uppercase() } else { plain.to_lowercase() })
}

// ---------------------------------------------------------------- Functions

extern "C" fn bits_per_pixel(d: i32) -> isize {
    match d & 0xff {
        8 => 32,
        s => s as isize * 4,
    }
}
extern "C" fn bits_per_sample(d: i32) -> isize {
    (d & 0xff) as isize
}
extern "C-unwind" fn space_of_depth(_: i32) -> Id {
    text("NSCalibratedRGBColorSpace")
}
extern "C" fn best_depth(_space: Id, _sample: isize, _pixel: isize, _planar: bool, exact: *mut bool) -> i32 {
    if !exact.is_null() {
        // SAFETY: a place of the caller's.
        unsafe { *exact = true };
    }
    DEPTH
}
extern "C" fn planar(_: i32) -> bool {
    false
}

pub fn symbols(syms: &mut std::collections::HashMap<&'static str, usize>) {
    let all: [(&'static str, P); 5] = [
        ("_NSBitsPerPixelFromDepth", bits_per_pixel as P),
        ("_NSBitsPerSampleFromDepth", bits_per_sample as P),
        ("_NSColorSpaceFromDepth", space_of_depth as P),
        ("_NSBestDepth", best_depth as P),
        ("_NSPlanarFromDepth", planar as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}

pub fn register() {
    let w = class("NSWindow");
    replace(w, &[("setFrameAutosaveName:", set_autosave_name as P), ("frameAutosaveName", autosave_name as P)]);
    methods(w, &[
        ("saveFrameUsingName:", save_frame as P), ("setFrameUsingName:", use_frame as P), ("setFrameUsingName:force:", use_frame_force as P), ("stringWithSavedFrame", saved_text as P), ("setFrameFromString:", from_text as P),
        ("zoom:", zoom as P), ("performZoom:", zoom as P), ("performMiniaturize:", put_away as P), ("toggleFullScreen:", whole_screen as P), ("setFrameTopLeftPoint:", put_top_left as P), ("cascadeTopLeftFromPoint:", cascade as P),
        ("constrainFrameRect:toScreen:", constrain as P), ("animationResizeTime:", resize_time as P), ("resizeIncrements", steps as P), ("setResizeIncrements:", set_steps as P), ("contentResizeIncrements", steps as P),
        ("setContentResizeIncrements:", set_steps as P), ("aspectRatio", ratio as P), ("setAspectRatio:", set_ratio as P), ("contentAspectRatio", ratio as P), ("setContentAspectRatio:", set_ratio as P),
        ("mouseLocationOutsideOfEventStream", pointer_in as P), ("setTitleWithRepresentedFilename:", title_of_file as P), ("setViewsNeedDisplay:", redraw as P), ("viewsNeedDisplay", needs as P), ("flushWindow", redraw_all as P),
        ("invalidateShadow", nothing as P), ("nextEventMatchingMask:", to_app_next as P), ("nextEventMatchingMask:untilDate:inMode:dequeue:", to_app_next_until as P), ("discardEventsMatchingMask:beforeEvent:", to_app_discard as P),
        ("postEvent:atStart:", to_app_post as P), ("currentEvent", to_app_current as P), ("update", update as P), ("inLiveResize", resizing_live as P), ("convertBaseToScreen:", to_screen as P), ("convertScreenToBase:", from_screen as P), ("convertRectToScreen:", rect_to_screen as P), ("convertRectFromScreen:", rect_from_screen as P),
        ("childWindows", children as P), ("setParentWindow:", set_parent as P), ("addChildWindow:ordered:", add_child as P), ("removeChildWindow:", remove_child as P),
        ("canStoreColor", yes as P), ("hasDynamicDepthLimit", no as P), ("depthLimit", depth as P), ("isFloatingPanel", no as P), ("worksWhenModal", no as P), ("isFlushWindowDisabled", no as P), ("backingAlignedRect:options:", aligned as P),
    ]);
    class_methods(w, &[("removeFrameUsingName:", forget_frame as P), ("standardWindowButton:forStyleMask:", button_for as P), ("minFrameWidthWithTitle:styleMask:", wide_enough as P), ("defaultDepthLimit", depth as P)]);
    let w = w as *mut _;
    bool_is_properties(w, &[("autodisplay", true), ("oneShot", false)]);
    for (k, usual) in [("hidesOnDeactivate", 0), ("canHide", 1), ("animationBehavior", 0), ("autorecalculatesKeyViewLoop", 0), ("showsToolbarButton", 0), ("backingType", 2), ("displaysWhenScreenProfileChanges", 0), ("allowsConcurrentViewDrawing", 1), ("preservesContentDuringLiveResize", 1), ("canBecomeVisibleWithoutLogin", 0)] {
        property(w, k, Kind::Int, None, usual);
    }
    property(w, "defaultButtonCell", Kind::Strong, None, 0);
    properties(w, Kind::Copy, &["miniwindowTitle"]);
    properties(w, Kind::Strong, &["miniwindowImage"]);
    properties(w, Kind::Int, &["restorationClass"]);

    let v = class("NSView");
    methods(v, &[
        ("safeAreaInsets", safe_insets as P), ("safeAreaRect", safe_rect as P), ("focusRingMaskBounds", own_bounds as P), ("viewWithTag:", with_tag as P), ("isDescendantOf:", is_in as P), ("ancestorSharedWithView:", shared as P),
        ("replaceSubview:with:", swap as P), ("setSubviews:", set_inside as P), ("removeFromSuperviewWithoutNeedingDisplay", remove_quietly as P), ("needsDisplay", needs_display as P), ("displayRect:", show_part as P),
        ("displayIfNeededInRect:", show_part as P), ("displayRectIgnoringOpacity:", show_part as P), ("canDraw", can_draw as P), ("getRectsBeingDrawn:count:", drawn_parts as P), ("needsToDrawRect:", must_draw as P), ("wantsDefaultClipping", yes as P),
        ("centerScanRect:", to_pixels as P), ("backingAlignedRect:options:", aligned as P), ("convertSize:fromView:", size_from as P), ("convertSize:toView:", size_to as P), ("convertPointToBacking:", point_to_pixels as P),
        ("convertPointFromBacking:", point_from_pixels as P), ("setBoundsOrigin:", set_bounds_origin as P), ("setBoundsSize:", set_bounds_size as P), ("translateOriginToPoint:", move_origin as P), ("scaleUnitSquareToSize:", scale_units as P),
        ("isRotatedFromBase", no as P), ("isRotatedOrScaledFromBase", is_scaled as P), ("isOpaque", no as P), ("addTrackingRect:owner:userData:assumeInside:", track as P), ("removeTrackingRect:", untrack as P), ("updateTrackingAreas", nothing as P),
        ("previousKeyView", previous_key as P), ("nextValidKeyView", next_valid as P), ("previousValidKeyView", previous_valid as P), ("canBecomeKeyView", can_be_key as P), ("opaqueAncestor", opaque_above as P),
        ("registeredDraggedTypes", dragged_types as P), ("mouseDownCanMoveWindow", drag_window as P), ("viewWillStartLiveResize", nothing as P), ("viewDidEndLiveResize", nothing as P), ("viewDidChangeBackingProperties", nothing as P),
        ("viewDidChangeEffectiveAppearance", nothing as P), ("viewDidHide", nothing as P), ("viewDidUnhide", nothing as P), ("prepareForReuse", nothing as P), ("noteFocusRingMaskChanged", nothing as P), ("drawFocusRingMask", nothing as P),
        ("needsPanelToBecomeKey", no as P), ("preservesContentDuringLiveResize", no as P), ("allowsVibrancy", no as P), ("isInFullScreenMode", no as P), ("bitmapImageRepForCachingDisplayInRect:", bitmap_for as P),
        ("cacheDisplayInRect:toBitmapImageRep:", draw_into as P), ("userInterfaceLayoutDirection", direction as P),
    ]);
    class_methods(v, &[("isCompatibleWithResponsiveScrolling", yes as P)]);
    {
        extern "C-unwind" fn first_mouse(_: Id, _: Sel, _: Id) -> bool {
            false
        }
        extern "C-unwind" fn tag(_: Id, _: Sel) -> isize {
            -1
        }
        methods(v, &[("acceptsFirstMouse:", first_mouse as P), ("shouldDelayWindowOrderingForEvent:", first_mouse as P), ("tag", tag as P)]);
        // Controls and what comes from a file keep one of their own.
        for c in ["NSImageView", "NSProgressIndicator", "NSBox", "NSTextView"] {
            if !class(c).is_null() {
                property(class(c) as *mut _, "tag", Kind::Int, None, 0);
            }
        }
    }
    let v = v as *mut _;
    for (k, usual) in [("focusRingType", 0), ("layerContentsRedrawPolicy", 2), ("layerContentsPlacement", 3), ("canDrawSubviewsIntoLayer", 0), ("layerUsesCoreImageFilters", 0), ("acceptsTouchEvents", 0), ("wantsRestingTouches", 0), ("canDrawConcurrently", 0), ("wantsBestResolutionOpenGLSurface", 0), ("wantsExtendedDynamicRangeOpenGLSurface", 0), ("prefersCompactControlSizeMetrics", 0)] {
        property(v, k, Kind::Int, None, usual);
    }

    let r = class("NSResponder");
    methods(r, &[
        ("tryToPerform:with:", try_perform as P), ("noResponderFor:", no_responder as P), ("validRequestorForSendType:returnType:", requestor as P), ("presentError:", present_error as P), ("willPresentError:", as_it_is as P),
        ("presentError:modalForWindow:delegate:didPresentSelector:contextInfo:", present_error_for as P), ("supplementalTargetForAction:sender:", target_beyond as P), ("validateProposedFirstResponder:forEvent:", may_be_first as P),
    ]);
    methods(r, passed_on!("magnifyWithEvent:" "rotateWithEvent:" "swipeWithEvent:" "smartMagnifyWithEvent:" "pressureChangeWithEvent:" "tabletPoint:" "tabletProximity:" "touchesBeganWithEvent:" "touchesMovedWithEvent:" "touchesEndedWithEvent:"
        "touchesCancelledWithEvent:" "helpRequested:" "cursorUpdate:" "quickLookWithEvent:" "beginGestureWithEvent:" "endGestureWithEvent:"));
    property(r as *mut _, "menu", Kind::Strong, None, 0);

    let a = class("NSApplication");
    replace(a, &[("willPresentError:", app_will_present as P)]);
    methods(a, &[("observeValueForKeyPath:ofObject:change:context:", app_told as P), 
        ("windowWithWindowNumber:", window_numbered as P), ("enumerateWindowsWithOptions:usingBlock:", each_window as P),
        ("makeWindowsPerform:inOrder:", windows_perform as P), ("miniaturizeAll:", put_all_away as P), ("arrangeInFront:", all_to_front as P), ("activate", become_active as P), ("orderFrontStandardAboutPanel:", standard_about as P),
        ("orderFrontStandardAboutPanelWithOptions:", standard_about_with as P), ("addWindowsItem:title:filename:", add_window_item as P), ("changeWindowsItem:title:filename:", change_window_item as P), ("removeWindowsItem:", remove_window_item as P),
        ("showHelp:", show_help as P), ("userInterfaceLayoutDirection", direction as P), ("isProtectedDataAvailable", yes as P),
    ]);
    properties(a as *mut _, Kind::Strong, &["servicesProvider"]);
    property(a as *mut _, "presentationOptions", Kind::Int, None, 0);
    property(a as *mut _, "automaticCustomizeTouchBarMenuItemEnabled", Kind::Int, Some("isAutomaticCustomizeTouchBarMenuItemEnabled"), 0);

    let s = class("NSScreen");
    methods(s, &[
        ("depth", depth as P), ("supportedWindowDepths", depths as P), ("canRepresentDisplayGamut:", shows_gamut as P), ("convertRectToBacking:", screen_to_pixels as P), ("convertRectFromBacking:", screen_from_pixels as P),
        ("backingAlignedRect:options:", aligned as P), ("safeAreaInsets", no_insets as P), ("auxiliaryTopLeftArea", no_rect as P), ("auxiliaryTopRightArea", no_rect as P), ("CGDirectDisplayID", display_number as P),
    ]);
    class_methods(s, &[("deepestScreen", main_screen as P), ("screensHaveSeparateSpaces", yes as P)]);

    let e = class("NSEvent");
    methods(e, &[("magnification", nothing_f64 as P), ("tangentialPressure", nothing_f64 as P), ("stageTransition", nothing_f64 as P)]);
    methods(e, &[("rotation", nothing_f32 as P)]);
    methods(e, &[("tilt", nothing_point as P)]);
    methods(e, &[("deviceID", nothing_isize as P), ("buttonMask", nothing_isize as P), ("vendorID", nothing_isize as P), ("tabletID", nothing_isize as P), ("pointingDeviceID", nothing_isize as P), ("systemTabletID", nothing_isize as P), ("vendorPointingDeviceType", nothing_isize as P), ("pointingDeviceSerialNumber", nothing_isize as P), ("uniqueID", nothing_isize as P), ("capabilityMask", nothing_isize as P), ("pointingDeviceType", nothing_isize as P), ("stage", nothing_isize as P)]);
    methods(e, &[("absoluteX", nothing_isize as P), ("absoluteY", nothing_isize as P), ("absoluteZ", nothing_isize as P)]);
    methods(e, &[("isEnteringProximity", nothing_bool as P), ("isDirectionInvertedFromDevice", nothing_bool as P)]);
    methods(e, &[("allTouches", no_touches as P), ("touchesMatchingPhase:inView:", no_touches_of as P), ("touchesForView:", no_touches_for as P), ("charactersByApplyingModifiers:", event_as as P)]);
    properties(e as *mut _, Kind::Int, &["trackingNumber", "userData"]);
    class_methods(e, &[("enterExitEventWithType:location:modifierFlags:timestamp:windowNumber:context:eventNumber:trackingNumber:userData:", enter_exit as P), ("isSwipeTrackingFromScrollEventsEnabled", no as P)]);
}
