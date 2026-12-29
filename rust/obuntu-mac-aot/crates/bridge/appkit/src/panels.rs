//! Windows that belong to another and go over it: popovers, lists of suggestions and other
//! windows without a frame. Each is a surface of its own on its host's connection, so the
//! desktop does not take it for a window to be tiled. And `NSPopover`.

use crate::controls::view;
use crate::drawing::{colour, context};
use crate::state::{store, ViewKind, ViewState};
use crate::views::{convert_rect, set_view_frame, view_add_subview, view_bounds_rect};
use crate::window::windows;
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_bridge_cg::cg_path::{replay_path_into_context, CGPath};
use obuntu_bridge_cg::{CGContext, CGPoint, CGRect, CGSize};
use obuntu_bridge_wayland::{Place, WaylandEvent};
use std::collections::HashMap;
use std::sync::Mutex;

/// How a window lies over another.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Seat {
    /// The window with the connection, and the one it opened from, which may be over it too.
    host: usize,
    from: usize,
    /// Where it is, from the top left of the host, in points.
    at: (f64, f64),
    size: (f64, f64),
    popup: Option<u32>,
    /// A click elsewhere ends it.
    fleeting: bool,
}
static SEATS: Mutex<Option<HashMap<usize, Seat>>> = Mutex::new(None);
fn seats<R>(f: impl FnOnce(&mut HashMap<usize, Seat>) -> R) -> R {
    f(SEATS.lock().unwrap().get_or_insert_with(HashMap::new))
}
fn seat(win: usize) -> Option<Seat> {
    seats(|s| s.get(&win).copied())
}
pub(crate) fn is_seated(win: usize) -> bool {
    seats(|s| s.contains_key(&win))
}
/// The window whose connection a window uses, its surface there, and where it is in it.
pub(crate) fn host_of(win: usize) -> (usize, Option<u32>, (f64, f64)) {
    seat(win).map_or((win, None, (0.0, 0.0)), |s| (s.host, s.popup, s.at))
}
fn size_of(win: usize) -> Option<CGRect> {
    windows().lock().unwrap().get(&win).filter(|w| !w.closed).map(|w| w.frame)
}
fn yes(o: Id, m: &str) -> bool {
    asks(o, m, &[])
}

/// The window one without a frame goes over: the one it is a child of, or else the one that
/// is used now. The first window of an app, such as a splash screen, has none.
pub(crate) fn wants_host(win: usize) -> Option<usize> {
    let map = windows().lock().unwrap();
    let w = map.get(&win)?;
    let shows = |i: &usize| *i != win && map.get(i).is_some_and(|o| o.visible && !o.closed && (o.wayland.is_some() || is_seated(*i)));
    if w.parent_window != 0 && shows(&w.parent_window) {
        return Some(w.parent_window);
    }
    const TITLED: usize = 1;
    const FULL_SCREEN: usize = 1 << 14;
    let bare = w.style_mask & (TITLED | FULL_SCREEN) == 0;
    // One as large as the host is a window of its own, whatever its frame looks like.
    let small = |h: &usize| map.get(h).is_some_and(|h| w.frame.size.width * w.frame.size.height < h.frame.size.width * h.frame.size.height * 0.8);
    if !bare {
        return None;
    }
    let key = map.iter().find(|(i, o)| o.is_key && shows(i)).map(|(i, _)| *i);
    key.or_else(|| map.iter().find(|(i, o)| o.is_main && shows(i)).map(|(i, _)| *i)).filter(small)
}
/// Puts a window over its host, where its frame says it is.
pub(crate) fn sit(win: usize, from: usize, fleeting: bool) -> bool {
    let (host, _, _) = host_of(from);
    let (Some(h), Some(w)) = (size_of(host), size_of(win)) else { return false };
    let at = (w.origin.x - h.origin.x, h.origin.y + h.size.height - w.origin.y - w.size.height);
    sit_at(win, from, at, fleeting)
}
fn sit_at(win: usize, from: usize, at: (f64, f64), fleeting: bool) -> bool {
    leave(win);
    let (host, above, base) = host_of(from);
    let Some(w) = size_of(win) else { return false };
    let mut s = Seat { host, from, at, size: (w.size.width, w.size.height), popup: None, fleeting };
    crate::window::composite_window(win);
    let r = |v: f64| v.round() as i32;
    let place = Place { beside: (r(at.0 - base.0), r(at.1 - base.1), 1, 1), offset: (0, 0), to_the_side: false, size: (w.size.width.ceil() as u32, w.size.height.ceil() as u32), grab: fleeting };
    let opened = windows().lock().unwrap().get_mut(&host).and_then(|h| h.wayland.as_mut()).map(|h| h.open_popup(above, place));
    match opened {
        Some(Ok((popup, at))) => (s.popup, s.at) = (Some(popup), (at.0 as f64, at.1 as f64)),
        Some(Err(e)) => {
            eprintln!("[AppKit] a window could not be shown over another: {e}");
            return false;
        }
        None => {}
    }
    seats(|all| all.insert(win, s));
    // Its frame is where the desktop put it.
    if let Some(h) = size_of(host) {
        if let Some(w) = windows().lock().unwrap().get_mut(&win) {
            w.visible = true;
            w.dirty = true;
            w.frame.origin = CGPoint { x: h.origin.x + s.at.0, y: h.origin.y + h.size.height - s.at.1 - w.frame.size.height };
        }
    }
    show(win);
    true
}
/// Shows what is drawn in a window that is over another.
pub(crate) fn show(win: usize) {
    let Some(s) = seat(win) else { return };
    let mut map = windows().lock().unwrap();
    let Some(picture) = map.get(&win).map(|w| (w.context.pixels().to_vec(), w.context.width, w.context.height, w.scale())) else { return };
    match s.popup {
        Some(p) => {
            if let Some(Err(e)) = map.get_mut(&s.host).and_then(|h| h.wayland.as_mut()).map(|h| h.present_popup(p, &picture.0, picture.1, picture.2, picture.3)) {
                eprintln!("[AppKit] a window over another could not be drawn: {e}");
            }
        }
        // A host that is not on a screen has it in its own picture.
        None => {
            if let Some(h) = map.get_mut(&s.host) {
                h.dirty = true;
            }
        }
    }
}
/// Takes a window, and those that opened from it, away from its host.
pub(crate) fn leave(win: usize) {
    let over: Vec<usize> = seats(|s| s.iter().filter(|(_, o)| o.from == win).map(|(w, _)| *w).collect());
    for o in over {
        send(o as Id, "orderOut:", &[0]);
        leave(o);
    }
    let Some(s) = seats(|s| s.remove(&win)) else { return };
    let mut map = windows().lock().unwrap();
    if let Some(h) = map.get_mut(&s.host) {
        h.dirty = true;
        if let (Some(p), Some(w)) = (s.popup, h.wayland.as_mut()) {
            w.close_popup(p);
        }
    }
}
/// A window whose frame changed goes there.
pub(crate) fn moved(win: usize) {
    // A popover places itself.
    let Some(s) = seat(win).filter(|_| props::load(win as Id, "popover") == 0) else { return };
    let (Some(h), Some(w)) = (size_of(s.host), size_of(win)) else { return };
    let at = (w.origin.x - h.origin.x, h.origin.y + h.size.height - w.origin.y - w.size.height);
    let same = (at.0 - s.at.0).abs() < 0.5 && (at.1 - s.at.1).abs() < 0.5 && (s.size.0 - w.size.width).abs() < 0.5 && (s.size.1 - w.size.height).abs() < 0.5;
    if !same {
        sit_at(win, s.from, at, s.fleeting);
    }
}
/// Draws those over a window that is not on a screen into its picture.
/// Whether a panel is drawn in a window.
pub(crate) fn is_over(host: usize) -> bool {
    seats(|s| s.values().any(|o| o.host == host && o.popup.is_none()))
}
pub(crate) fn draw_over(host: usize, c: &mut CGContext, scale: f64) {
    let mut all: Vec<(usize, Seat)> = seats(|s| s.iter().filter(|(_, o)| o.host == host && o.popup.is_none()).map(|(w, s)| (*w, *s)).collect());
    // What opened from another is over it.
    all.sort_by_key(|(_, s)| s.from != host);
    for (w, s) in all {
        crate::window::composite_window(w);
        let Some(img) = windows().lock().unwrap().get(&w).filter(|w| w.visible).map(|w| w.context.to_image()) else { continue };
        let at = CGRect::new(s.at.0, s.at.1, img.width as f64 / scale, img.height as f64 / scale);
        c.draw_image(at, &img);
    }
}
/// The window over a host that an event at a point is for, and the point in it.
pub(crate) fn under(host: usize, x: f64, y: f64) -> Option<(usize, f64, f64)> {
    let mut all: Vec<(usize, Seat)> = seats(|s| s.iter().filter(|(_, o)| o.host == host).map(|(w, s)| (*w, *s)).collect());
    all.sort_by_key(|(_, s)| s.from == host);
    all.into_iter().find_map(|(w, s)| {
        let f = size_of(w)?;
        let (x, y) = (x - s.at.0, y - s.at.1);
        (x >= 0.0 && y >= 0.0 && x < f.size.width && y < f.size.height && !yes(w as Id, "ignoresMouseEvents")).then_some((w, x, y))
    })
}
/// The window keys that come to a host are for.
pub(crate) fn key_target(host: usize) -> usize {
    let key = windows().lock().unwrap().iter().find(|(_, w)| w.is_key && w.visible).map_or(host, |(i, _)| *i);
    if host_of(key).0 == host { key } else { host }
}
/// The desktop closed a window's surface, as a click elsewhere does.
pub(crate) fn done(host: usize, popup: u32) {
    let Some(w) = seats(|s| s.iter().find(|(_, o)| o.host == host && o.popup == Some(popup)).map(|(w, _)| *w)) else { return };
    finish(w);
}
fn finish(w: usize) {
    let p = props::load(w as Id, "popover") as Id;
    if p.is_null() { send(w as Id, "orderOut:", &[0]) } else { send(p, "performClose:", &[0]) };
}
/// Before a press on a host: what goes away with a click elsewhere does so, off a screen too.
pub(crate) fn pressed_outside(host: usize, x: f64, y: f64) {
    let on = under(host, x, y).map(|u| u.0);
    let gone: Vec<usize> = seats(|s| s.iter().filter(|(w, o)| o.host == host && o.fleeting && Some(**w) != on && !on.is_some_and(|on| s.get(&on).is_some_and(|x| x.from == **w))).map(|(w, _)| *w).collect());
    gone.into_iter().for_each(finish);
}
/// Escape closes what goes away by itself; true if it did.
pub(crate) fn escaped(win: usize) -> bool {
    let p = props::load(win as Id, "popover") as Id;
    if p.is_null() || !seat(win).is_some_and(|s| s.fleeting) {
        return false;
    }
    send(p, "performClose:", &[0]);
    true
}
/// Events a host gets go on to those over it.
pub(crate) fn route(host: usize, ev: &WaylandEvent) -> Option<(usize, WaylandEvent)> {
    static LAST: Mutex<Option<(usize, usize)>> = Mutex::new(None);
    if !seats(|s| s.values().any(|o| o.host == host)) {
        return None;
    }
    match ev {
        WaylandEvent::PointerEnter { x, y } | WaylandEvent::PointerMotion { x, y } => {
            // A drag stays with the window it began in.
            let dragged = LAST.lock().unwrap().filter(|l| l.0 == host && crate::input::is_pressed()).map(|l| l.1);
            let (w, x, y) = match dragged {
                Some(w) if w != host => seat(w).map(|s| (w, x - s.at.0, y - s.at.1))?,
                Some(_) => return None,
                None => under(host, *x, *y).unwrap_or((host, *x, *y)),
            };
            *LAST.lock().unwrap() = Some((host, w));
            (w != host).then_some((w, WaylandEvent::PointerMotion { x, y }))
        }
        WaylandEvent::PointerButton { .. } | WaylandEvent::Scroll { .. } => {
            let w = LAST.lock().unwrap().filter(|l| l.0 == host).map(|l| l.1).filter(|&w| w != host && is_seated(w))?;
            Some((w, ev.clone()))
        }
        WaylandEvent::Key(_) => Some(key_target(host)).filter(|&k| k != host).map(|k| (k, ev.clone())),
        _ => None,
    }
}

// ---------------------------------------------------------------- NSPopover

/// The arrow's length and half its width, and the room for the shadow around it all.
const ARROW: f64 = 11.0;
const HALF: f64 = 12.0;
const ROUND: f64 = 10.0;
const SHADE: f64 = 14.0;
/// `NSRectEdge`: the side of the view the popover is on.
const LEFT: usize = 0;
const BELOW: usize = 1;
const RIGHT: usize = 2;

fn number(o: Id, m: &str) -> usize {
    send(o, m, &[]) as usize
}
fn window_of(p: Id) -> Id {
    props::load(p, "window") as Id
}
fn is_shown(p: Id) -> bool {
    let w = window_of(p) as usize;
    w != 0 && (is_seated(w) || props::load(w as Id, "alone") != 0 && yes(w as Id, "isVisible"))
}
fn tell(p: Id, name: &str, message: &str) {
    let d = send(p, "delegate", &[]);
    if responds(d, message) {
        send(d, message, &[send(class("NSNotification"), "notificationWithName:object:", &[text(name) as usize, p as usize]) as usize]);
    }
    notify(name, p, NIL);
}
#[derive(Default)]
struct Size(CGSize);
fn content_size(p: Id) -> CGSize {
    let own = with::<Size, _>(props::companion::<Size>(p, "contentSize"), |s| s.0);
    if own.width > 0.0 && own.height > 0.0 {
        return own;
    }
    let c = send(p, "contentViewController", &[]);
    let v = send(c, "view", &[]);
    let ask = |o: Id, m: &str| {
        let s = obuntu_abi_objc::selector::intern_sel(m);
        let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(o), s) as usize;
        if o.is_null() || f == 0 { (0.0, 0.0) } else { obuntu_abi_darwin::guest_call::call_c_for_pair(f, &[o as u64, s as u64], &[]) }
    };
    // What the controller would like, what its view needs, or how large the view is.
    let wants = if responds(c, "preferredContentSize") { ask(c, "preferredContentSize") } else { (0.0, 0.0) };
    if wants.0 > 0.0 && wants.1 > 0.0 {
        return CGSize { width: wants.0, height: wants.1 };
    }
    let (now, needs) = (view(v).map_or(CGSize::default(), |v| v.frame.size), ask(v, "fittingSize"));
    let or = |a: f64, b: f64| if a > 1.0 { a } else { b };
    CGSize { width: or(needs.0, now.width), height: or(needs.1, now.height) }
}
extern "C-unwind" fn po_size(p: Id, _: Sel) -> CGSize {
    content_size(p)
}
extern "C-unwind" fn po_set_size(p: Id, _: Sel, s: CGSize) {
    with::<Size, _>(props::companion::<Size>(p, "contentSize"), |x| x.0 = s);
    if is_shown(p) {
        place(p);
    }
}
extern "C-unwind" fn po_set_controller(p: Id, _: Sel, c: Id) {
    props::store(p, "contentViewController", Kind::Strong, c as u64);
    if is_shown(p) {
        place(p);
    }
}
extern "C-unwind" fn po_show(p: Id, _: Sel, r: CGRect, over: Id, edge: usize) {
    let from = send(over, "window", &[]);
    if from.is_null() || send(p, "contentViewController", &[]).is_null() {
        obuntu_abi_foundation::extras::raise("NSInvalidArgumentException", "a popover needs a content view controller, and a view that is in a window");
        return;
    }
    // No rectangle means all of the view.
    let r = if r.size.width <= 0.0 || r.size.height <= 0.0 { view_bounds_rect(over as usize) } else { r };
    props::store(p, "over", Kind::Strong, over as u64);
    props::store(p, "edge", Kind::Int, edge as u64);
    with::<Around, _>(props::companion::<Around>(p, "around"), |a| a.0 = r);
    let was = is_shown(p);
    if !was {
        tell(p, "NSPopoverWillShowNotification", "popoverWillShow:");
    }
    let placed = if is_a(from, "NSStatusBarWindow") { place_alone(p) } else { place(p) };
    if placed && !was {
        let c = send(p, "contentViewController", &[]);
        send(c, "viewWillAppear", &[]);
        let w = window_of(p);
        if yes(w, "canBecomeKeyWindow") {
            send(w, "makeKeyWindow", &[]);
        }
        send(c, "viewDidAppear", &[]);
        tell(p, "NSPopoverDidShowNotification", "popoverDidShow:");
    }
}
#[derive(Default)]
struct Around(CGRect);
/// Puts the popover beside what it is about, on the side with room for it.
fn place(p: Id) -> bool {
    let over = props::load(p, "over") as Id;
    let from = send(over, "window", &[]) as usize;
    let (host, _, base) = host_of(from);
    let (Some(h), Some(f)) = (size_of(host), size_of(from)) else { return false };
    let a = convert_rect(with::<Around, _>(props::companion::<Around>(p, "around"), |a| a.0), over as usize, 0);
    // From the top left of the host.
    let a = CGRect::new(base.0 + a.origin.x, base.1 + f.size.height - a.origin.y - a.size.height, a.size.width, a.size.height);
    let s = content_size(p);
    let flipped = crate::state::view_is_flipped(over as usize);
    let mut side = props::load(p, "edge") as usize & 3;
    // The least y is the top of a view that counts down.
    if flipped && (side == BELOW || side == 3) {
        side = 4 - side;
    }
    const ABOVE: usize = 3;
    let beside = side == LEFT || side == RIGHT;
    let (w, t) = if beside { (s.width + ARROW, s.height) } else { (s.width, s.height + ARROW) };
    let left = |side: usize| match side {
        LEFT => a.origin.x - w,
        RIGHT => a.origin.x + a.size.width,
        _ => a.origin.x + (a.size.width - w) * 0.5,
    };
    let top = |side: usize| match side {
        ABOVE => a.origin.y - t,
        BELOW => a.origin.y + a.size.height,
        _ => a.origin.y + (a.size.height - t) * 0.5,
    };
    // Off the screen it goes to the other side; how large the screen is around the host is
    // told by its own place on it.
    let screen = send(host as Id, "screen", &[]);
    let whole = if screen.is_null() { h } else { call_rect(screen, "visibleFrame") };
    let room = CGRect::new(whole.origin.x - h.origin.x, h.origin.y + h.size.height - whole.origin.y - whole.size.height, whole.size.width, whole.size.height);
    let fits = |side: usize| match side {
        LEFT => left(side) >= room.origin.x,
        RIGHT => left(side) + w <= room.origin.x + room.size.width,
        ABOVE => top(side) >= room.origin.y,
        _ => top(side) + t <= room.origin.y + room.size.height,
    };
    let other = [RIGHT, ABOVE, LEFT, BELOW][side];
    if !fits(side) && fits(other) {
        side = other;
    }
    let mut at = (left(side), top(side));
    let mid = (a.origin.x + a.size.width * 0.5, a.origin.y + a.size.height * 0.5);
    if beside {
        at.1 = at.1.clamp(room.origin.y, (room.origin.y + room.size.height - t).max(room.origin.y));
    } else {
        at.0 = at.0.clamp(room.origin.x, (room.origin.x + room.size.width - w).max(room.origin.x));
    }
    let tip = if beside { mid.1 - at.1 } else { mid.0 - at.0 };

    let win = popover_window(p);
    props::store(win, "alone", Kind::Int, 0);
    let size = CGSize { width: w + 2.0 * SHADE, height: t + 2.0 * SHADE };
    let frame_view = {
        let mut map = windows().lock().unwrap();
        let Some(ws) = map.get_mut(&(win as usize)) else { return false };
        ws.frame.size = size;
        ws.frame_view
    };
    crate::window::set_frame_size(win as usize, size.width, size.height);
    let skin = send(win, "contentView", &[]);
    set_view_frame(skin, CGRect::new(0.0, 0.0, size.width, size.height));
    let _ = frame_view;
    props::store(skin, "side", Kind::Int, side as u64);
    props::store(skin, "tip", Kind::Real, (tip + SHADE).to_bits());
    let v = send(send(p, "contentViewController", &[]), "view", &[]);
    if view(v).is_some_and(|x| x.superview != skin as usize) {
        view_add_subview(skin, v);
    }
    // The skin counts y down.
    let inner = CGRect::new(SHADE + if side == RIGHT { ARROW } else { 0.0 }, SHADE + if side == BELOW { ARROW } else { 0.0 }, s.width, s.height);
    crate::views::change_view_frame(v, inner);
    const TRANSIENT: usize = 1;
    const SEMITRANSIENT: usize = 2;
    let fleeting = matches!(number(p, "behavior"), TRANSIENT | SEMITRANSIENT);
    sit_at(win as usize, from, (at.0 - SHADE, at.1 - SHADE), fleeting)
}
/// A popover of something on the desktop's bar, which is no window of the app's: it is a window
/// by itself, and goes when it is left.
fn place_alone(p: Id) -> bool {
    let (s, win) = (content_size(p), popover_window(p));
    let size = CGSize { width: s.width + 2.0 * SHADE, height: s.height + ARROW + 2.0 * SHADE };
    crate::window::set_frame_size(win as usize, size.width, size.height);
    let skin = send(win, "contentView", &[]);
    set_view_frame(skin, CGRect::new(0.0, 0.0, size.width, size.height));
    props::store(skin, "side", Kind::Int, BELOW as u64);
    props::store(skin, "tip", Kind::Real, (size.width * 0.5).to_bits());
    let v = send(send(p, "contentViewController", &[]), "view", &[]);
    if view(v).is_some_and(|x| x.superview != skin as usize) {
        view_add_subview(skin, v);
    }
    crate::views::change_view_frame(v, CGRect::new(SHADE, SHADE + ARROW, s.width, s.height));
    props::store(win, "alone", Kind::Int, 1);
    send(win, "orderFront:", &[0]);
    const APPS_OWN: u64 = 0;
    if number(p, "behavior") as u64 != APPS_OWN && props::load(win, "leaves") == 0 {
        // Another window of the desktop's is a click elsewhere.
        props::store(win, "leaves", Kind::Int, 1);
        let weak = Weak::new(p);
        let block = objc_autorelease(obuntu_abi_objc::blocks::host_block(1, move |_| {
            let p = weak.held();
            if !p.get().is_null() && is_shown(p.get()) {
                send(p.get(), "close", &[]);
            }
        }) as Id);
        send(send(class("NSNotificationCenter"), "defaultCenter", &[]), "addObserverForName:object:queue:usingBlock:", &[text("NSWindowDidResignKeyNotification") as usize, win as usize, 0, block as usize]);
    }
    true
}
fn call_rect(o: Id, m: &str) -> CGRect {
    let s = obuntu_abi_objc::selector::intern_sel(m);
    let f = obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(o), s) as usize;
    let [x, y, w, h] = obuntu_abi_darwin::guest_call::call_c_for_four(f, &[o as u64, s as u64]);
    CGRect::new(x, y, w, h)
}
fn popover_window(p: Id) -> Id {
    let known = window_of(p);
    if !known.is_null() {
        return known;
    }
    let w = crate::window::create_window("", 10, 10);
    if let Some(s) = windows().lock().unwrap().get_mut(&(w as usize)) {
        s.style_mask = 0;
        (s.background_color, s.background_from) = ([0.0; 4], 0);
        s.released_when_closed = false;
    }
    let skin = objc_autorelease(send(send(class("_ObuntuPopoverView"), "alloc", &[]), "init", &[]));
    store().lock().unwrap().views.entry(skin as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::default()));
    send(w, "setContentView:", &[skin as usize]);
    // It takes the keys though it has no title.
    props::store(w, "popover", Kind::Assign, p as u64);
    props::store(p, "window", Kind::Strong, w as u64);
    w
}
/// The outline: a rounded box with an arrow on the side of what it is about.
fn outline(size: CGSize, side: usize, tip: f64) -> CGPath {
    let mut p = CGPath::new();
    let (mut l, mut t, mut r, mut b) = (SHADE, SHADE, size.width - SHADE, size.height - SHADE);
    match side {
        LEFT => r -= ARROW,
        RIGHT => l += ARROW,
        BELOW => t += ARROW,
        _ => b -= ARROW,
    }
    let k = ROUND;
    const BOW: f64 = 0.447_715_25;
    let across = tip.clamp(l + k + HALF, (r - k - HALF).max(l + k + HALF));
    let along = tip.clamp(t + k + HALF, (b - k - HALF).max(t + k + HALF));
    p.move_to(None, l + k, t);
    if side == BELOW {
        for (x, y) in [(across - HALF, t), (across, t - ARROW), (across + HALF, t)] {
            p.add_line_to(None, x, y);
        }
    }
    p.add_line_to(None, r - k, t);
    p.add_curve_to(None, r - k * BOW, t, r, t + k * BOW, r, t + k);
    if side == LEFT {
        for (x, y) in [(r, along - HALF), (r + ARROW, along), (r, along + HALF)] {
            p.add_line_to(None, x, y);
        }
    }
    p.add_line_to(None, r, b - k);
    p.add_curve_to(None, r, b - k * BOW, r - k * BOW, b, r - k, b);
    if side > RIGHT {
        for (x, y) in [(across + HALF, b), (across, b + ARROW), (across - HALF, b)] {
            p.add_line_to(None, x, y);
        }
    }
    p.add_line_to(None, l + k, b);
    p.add_curve_to(None, l + k * BOW, b, l, b - k * BOW, l, b - k);
    if side == RIGHT {
        for (x, y) in [(l, along + HALF), (l - ARROW, along), (l, along - HALF)] {
            p.add_line_to(None, x, y);
        }
    }
    p.add_line_to(None, l, t + k);
    p.add_curve_to(None, l, t + k * BOW, l + k * BOW, t, l + k, t);
    p.close_subpath();
    p
}
extern "C-unwind" fn skin_draw(v: Id, _: Sel, _: CGRect) {
    let Some(c) = context() else { return };
    let size = view_bounds_rect(v as usize).size;
    let p = outline(size, props::load(v, "side") as usize, f64::from_bits(props::load(v, "tip")));
    let semantic = |n: &str| colour(send(class("NSColor"), n, &[]));
    c.save_gstate();
    c.gstate.shadow = Some(obuntu_bridge_cg::types::Shadow { offset: (0.0, 3.0 * c.scale()), blur: 10.0 * c.scale(), color: [0.0, 0.0, 0.0, 0.45] });
    c.gstate.fill_color = semantic("windowBackgroundColor");
    c.begin_path();
    replay_path_into_context(c, &p);
    c.fill_path();
    c.restore_gstate();
    c.gstate.stroke_color = semantic("separatorColor");
    c.set_line_width(1.0);
    c.begin_path();
    replay_path_into_context(c, &p);
    c.stroke_path();
}
extern "C-unwind" fn skin_flipped(_: Id, _: Sel) -> bool {
    true
}
extern "C-unwind" fn po_close(p: Id, _: Sel) {
    if !is_shown(p) {
        return;
    }
    tell(p, "NSPopoverWillCloseNotification", "popoverWillClose:");
    let c = send(p, "contentViewController", &[]);
    send(c, "viewWillDisappear", &[]);
    let (w, over) = (window_of(p), props::load(p, "over") as Id);
    let was_key = yes(w, "isKeyWindow");
    leave(w as usize);
    send(w, "orderOut:", &[0]);
    if was_key {
        // The keys go back to where they were.
        let from = send(over, "window", &[]);
        send(from, "makeKeyWindow", &[]);
    }
    props::store(p, "over", Kind::Strong, 0);
    send(c, "viewDidDisappear", &[]);
    tell(p, "NSPopoverDidCloseNotification", "popoverDidClose:");
}
extern "C-unwind" fn po_perform_close(p: Id, s: Sel, _: Id) {
    let d = send(p, "delegate", &[]);
    if !responds(d, "popoverShouldClose:") || asks(d, "popoverShouldClose:", &[p as usize]) {
        po_close(p, s);
    }
}
extern "C-unwind" fn po_is_shown(p: Id, _: Sel) -> bool {
    is_shown(p)
}
extern "C-unwind" fn po_around(p: Id, _: Sel) -> CGRect {
    with::<Around, _>(props::companion::<Around>(p, "around"), |a| a.0)
}
extern "C-unwind" fn po_set_around(p: Id, _: Sel, r: CGRect) {
    with::<Around, _>(props::companion::<Around>(p, "around"), |a| a.0 = r);
    if is_shown(p) {
        place(p);
    }
}

pub(crate) fn register() {
    use obuntu_abi_foundation::payload::{override_method, subclass};
    let replace = |c: Id, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    let p = class("NSPopover");
    for (k, kind, usual) in [("contentViewController", Kind::Strong, 0), ("delegate", Kind::Assign, 0), ("behavior", Kind::Int, 0), ("animates", Kind::Int, 1), ("appearance", Kind::Strong, 0), ("hasFullSizeContent", Kind::Int, 0)] {
        props::property(p as *mut _, k, kind, None, usual);
    }
    replace(p, &[
        ("contentViewController", get::<0> as P), ("delegate", get::<1> as P),
        ("setContentViewController:", po_set_controller as P),
        ("contentSize", po_size as P), ("setContentSize:", po_set_size as P),
        ("showRelativeToRect:ofView:preferredEdge:", po_show as P),
        ("close", po_close as P), ("performClose:", po_perform_close as P),
        ("isShown", po_is_shown as P), ("positioningRect", po_around as P), ("setPositioningRect:", po_set_around as P),
    ]);
    let v = subclass("_ObuntuPopoverView", "NSView");
    replace(v, &[("drawRect:", skin_draw as P), ("isFlipped", skin_flipped as P)]);
}
extern "C-unwind" fn get<const K: usize>(p: Id, _: Sel) -> Id {
    props::load(p, ["contentViewController", "delegate"][K]) as Id
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::make_view_with_frame;

    fn popover(size: (f64, f64)) -> (Id, Id) {
        let c = objc_autorelease(send(send(class("NSViewController"), "alloc", &[]), "init", &[]));
        send(c, "setView:", &[make_view_with_frame(CGRect::new(0.0, 0.0, size.0, size.1)) as usize]);
        let p = objc_autorelease(send(send(class("NSPopover"), "alloc", &[]), "init", &[]));
        send(p, "setContentViewController:", &[c as usize]);
        (p, c)
    }

    #[test]
    fn a_popover_opens_beside_what_it_is_about() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        crate::init_appkit_classes();
        let win = crate::window::create_window("host", 400, 300);
        let content = make_view_with_frame(CGRect::new(0.0, 0.0, 400.0, 300.0));
        send(win, "setContentView:", &[content as usize]);
        let button = make_view_with_frame(CGRect::new(100.0, 200.0, 60.0, 20.0));
        view_add_subview(content, button);
        let (p, c) = popover((120.0, 80.0));
        po_show(p, std::ptr::null(), CGRect::default(), button, BELOW);
        assert!(yes(p, "isShown"));
        let w = window_of(p) as usize;
        // The button is 80 from the top; the box hangs under its middle, with room for a shadow.
        assert_eq!(seat(w).unwrap().at, (130.0 - 60.0 - SHADE, 100.0 - SHADE));
        let v = send(c, "view", &[]);
        assert_eq!(view(v).unwrap().frame, CGRect::new(SHADE, SHADE + ARROW, 120.0, 80.0));
        let (hit, x, y) = under(win as usize, 130.0, 130.0).unwrap();
        assert_eq!((hit, x, y), (w, 60.0 + SHADE, 30.0 + SHADE));
        assert!(under(win as usize, 10.0, 10.0).is_none());
        send(p, "performClose:", &[0]);
        assert!(!yes(p, "isShown") && !is_seated(w));
    }
}
