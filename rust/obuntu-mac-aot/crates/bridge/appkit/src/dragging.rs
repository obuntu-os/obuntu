//! Drag and drop: sessions an app begins, and what views and windows are told of things
//! dragged over them. On a desktop the compositor carries what is dragged, to other programs
//! too; a window that is not on one follows the pointer itself.

use crate::controls::view;
use crate::pasteboard;
use crate::state::store;
use crate::views::{convert_point, convert_rect, view_bounds_rect};
use crate::window::windows;
use obuntu_abi_darwin::guest_call::{call_c_for_four, call_c_fp};
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGContext, CGImage, CGPoint, CGRect, CGSize};
use obuntu_bridge_wayland::drag::{Icon, COPY, MOVE};
use obuntu_bridge_wayland::WaylandEvent;
use std::sync::Mutex;

/// `NSDragOperation`.
pub(crate) const COPIES: usize = 1;
const LINKS: usize = 2;
pub(crate) const GENERIC: usize = 4;
pub(crate) const MOVES: usize = 16;
const DELETES: usize = 32;
pub(crate) const EVERY: usize = usize::MAX;

fn method(o: Id, m: &str) -> usize {
    if o.is_null() { 0 } else { class_getMethodImplementation(object_getClass(o), intern_sel(m)) as usize }
}
fn number(o: Id, m: &str) -> usize {
    send(o, m, &[]) as usize
}

// ---------------------------------------------------------------- What goes on

/// Something this app drags.
#[derive(Clone)]
struct Out {
    session: Held,
    source: Held,
    host: usize,
    /// The compositor carries it.
    carried: bool,
    picture: Option<std::sync::Arc<CGImage>>,
    /// Where the pointer is in the picture, in points, and where it is now.
    grip: (f64, f64),
    at: (f64, f64),
    /// What a view of this app did with it.
    done: Option<usize>,
}
static OUT: Mutex<Option<Out>> = Mutex::new(None);
/// What the thing dragged is over, and what would be done with it there.
#[derive(Clone, Default)]
struct Over {
    target: Held,
    does: usize,
}
static OVER: Mutex<Option<Over>> = Mutex::new(None);

pub(crate) fn is_followed_here() -> bool {
    OUT.lock().unwrap().as_ref().is_some_and(|o| !o.carried)
}
fn out() -> Option<Out> {
    OUT.lock().unwrap().clone()
}
fn board() -> Id {
    pasteboard::named_board("Apple CFPasteboard drag")
}
fn on_screen(win: usize, p: CGPoint) -> CGPoint {
    let o = windows().lock().unwrap().get(&win).map_or(CGPoint { x: 0.0, y: 0.0 }, |w| w.frame.origin);
    CGPoint { x: o.x + p.x, y: o.y + p.y }
}
fn mask_of(source: Id, session: Id, inside: bool) -> usize {
    let m = "draggingSession:sourceOperationMaskForDraggingContext:";
    if responds(source, m) {
        return send(source, m, &[session as usize, inside as usize]) as usize;
    }
    // Sources of the older kind say it for each side of the app's edge.
    let old = "draggingSourceOperationMaskForLocal:";
    if responds(source, old) { send(source, old, &[inside as usize]) as usize } else { EVERY }
}
fn to_source(source: Id, m: &str, session: Id, p: CGPoint, more: &[u64]) {
    let f = method(source, m);
    if f != 0 {
        let mut ints = vec![source as u64, intern_sel(m) as u64, session as u64];
        ints.extend(more);
        call_c_fp(f, &ints, &[p.x, p.y]);
    }
}

// ---------------------------------------------------------------- Beginning

fn frame_of(o: Id, m: &str) -> CGRect {
    let f = method(o, m);
    if f == 0 {
        return CGRect::default();
    }
    let [x, y, w, h] = call_c_for_four(f, &[o as u64, intern_sel(m) as u64]);
    CGRect::new(x, y, w, h)
}
/// The picture of all the items, and where it is in the view.
fn picture(v: Id, items: &[Id]) -> Option<(CGImage, CGRect, u32)> {
    let mut parts: Vec<(CGRect, Id)> = Vec::new();
    for &i in items {
        let f = frame_of(i, "draggingFrame");
        for c in list(send(i, "imageComponents", &[])) {
            let r = frame_of(c, "frame");
            let image = send(c, "contents", &[]);
            if !image.is_null() {
                parts.push((CGRect::new(f.origin.x + r.origin.x, f.origin.y + r.origin.y, r.size.width, r.size.height), image));
            }
        }
    }
    const MOST: usize = 50;
    parts.truncate(MOST);
    let first = parts.first()?.0;
    let all = parts.iter().fold(first, |a, (r, _)| {
        let (x, y) = (a.origin.x.min(r.origin.x), a.origin.y.min(r.origin.y));
        CGRect::new(x, y, (a.origin.x + a.size.width).max(r.origin.x + r.size.width) - x, (a.origin.y + a.size.height).max(r.origin.y + r.size.height) - y)
    });
    let (w, h) = (all.size.width.ceil().clamp(1.0, 600.0), all.size.height.ceil().clamp(1.0, 600.0));
    let scale = obuntu_bridge_wayland::window_scale().max(1);
    let mut c = CGContext::new(w as u32 * scale, h as u32 * scale);
    c.scale_ctm(scale as f64, scale as f64);
    c.gstate.alpha = 0.8;
    let down = crate::state::view_is_flipped(v as usize);
    for (r, image) in parts {
        let y = if down { r.origin.y - all.origin.y } else { all.origin.y + all.size.height - r.origin.y - r.size.height };
        if let Some((_, img)) = crate::image::image_bitmap(image as usize).filter(|i| i.1 >= 0x1000) {
            c.draw_image(CGRect::new(r.origin.x - all.origin.x, y, r.size.width, r.size.height), unsafe { &*(img as *const CGImage) });
        }
    }
    Some((c.to_image(), all, scale))
}
/// Starts dragging items from a view, as the press that is held goes on.
pub(crate) fn begin(v: Id, items: Id, event: Id, source: Id) -> Id {
    let all = list(items);
    let win = send(v, "window", &[]) as usize;
    if all.is_empty() || win == 0 || out().is_some() {
        return NIL;
    }
    let session = objc_autorelease(send(send(class("NSDraggingSession"), "alloc", &[]), "init", &[]));
    let b = board();
    send(b, "clearContents", &[]);
    send(b, "writeObjects:", &[array(all.iter().map(|&i| send(i, "item", &[])).filter(|i| !i.is_null()).collect()) as usize]);
    begin_with(v, &all, event, source, session, None)
}
/// The same once the board has what is dragged; the picture may be given.
fn begin_with(v: Id, items: &[Id], event: Id, source: Id, session: Id, given: Option<(CGImage, CGRect, u32)>) -> Id {
    let b = board();
    let win = send(v, "window", &[]) as usize;
    let (host, _, base) = crate::panels::host_of(win);
    let p = crate::indicators::pointer(v, event);
    let in_window = convert_point(p, v as usize, 0);
    props::store(session, "draggingPasteboard", Kind::Strong, b as u64);
    props::store(session, "draggingSequenceNumber", Kind::Int, next_number());
    let made = given.or_else(|| picture(v, items));
    // From the top left of the picture.
    let down = crate::state::view_is_flipped(v as usize);
    let grip = made.as_ref().map_or((0.0, 0.0), |(_, r, _)| (p.x - r.origin.x, if down { p.y - r.origin.y } else { r.origin.y + r.size.height - p.y }));
    let height = windows().lock().unwrap().get(&win).map_or(0.0, |w| w.frame.size.height);
    let at = (in_window.x + base.0, height - in_window.y + base.1);
    let start = on_screen(win, in_window);
    set_place(session, start);
    let outside = mask_of(source, session, false);
    let mut contents = pasteboard::contents(b);
    if contents.is_empty() {
        // Something the app keeps to itself still has to be called something.
        contents.push(("application/x-obuntu-mac-drag".into(), Vec::new()));
    }
    let actions = if outside & (COPIES | LINKS | GENERIC) != 0 { COPY } else { 0 } | if outside & (MOVES | DELETES) != 0 { MOVE } else { 0 };
    // Inside of the app a view may do what is not let be done outside of it.
    let inside = mask_of(source, session, true);
    let actions = actions | if inside & (COPIES | LINKS | GENERIC) != 0 { COPY } else { 0 } | if inside & MOVES != 0 { MOVE } else { 0 };
    *OUT.lock().unwrap() = Some(Out { session: Held::new(session), source: Held::new(source), host, carried: false, picture: made.as_ref().map(|m| std::sync::Arc::new(m.0.clone())), grip, at, done: None });
    to_source(source, "draggingSession:willBeginAtPoint:", session, start, &[]);
    crate::input::drag_began();
    let icon = made.as_ref().map(|(i, _, scale)| Icon { rgba: &i.rgba, width: i.width, height: i.height, scale: *scale, at: (grip.0.round() as i32, grip.1.round() as i32) });
    let started = windows().lock().unwrap().get_mut(&host).and_then(|w| w.wayland.as_mut()).map(|w| w.start_drag(std::sync::Arc::new(contents), actions, icon));
    match started {
        Some(Ok(true)) => {
            crate::input::let_go_of_buttons();
            if let Some(o) = OUT.lock().unwrap().as_mut() {
                o.carried = true;
            }
        }
        Some(Err(e)) => eprintln!("[AppKit] something could not be dragged: {e}"),
        _ => {}
    }
    session
}
fn next_number() -> u64 {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
}
#[derive(Default)]
struct Place(CGPoint);
fn set_place(o: Id, p: CGPoint) {
    with::<Place, _>(props::companion::<Place>(o, "place"), |x| x.0 = p);
}
extern "C-unwind" fn place(o: Id, _: Sel) -> CGPoint {
    with::<Place, _>(props::companion::<Place>(o, "place"), |x| x.0)
}
fn ended(does: usize) {
    let Some(o) = OUT.lock().unwrap().take() else { return };
    let (session, source) = (o.session.get(), o.source.get());
    let p = place(session, std::ptr::null());
    to_source(source, "draggingSession:endedAtPoint:operation:", session, p, &[does as u64]);
    let old = "draggedImage:endedAt:operation:";
    if responds(source, old) {
        call_c_fp(method(source, old), &[source as u64, intern_sel(old) as u64, 0, does as u64], &[p.x, p.y]);
    }
    send(board(), "clearContents", &[]);
    if let Some(w) = windows().lock().unwrap().get_mut(&o.host) {
        w.dirty = true;
    }
}

// ---------------------------------------------------------------- Over views and windows

/// Whether something takes any of the kinds on the board.
fn takes(types: &[String], have: &[String]) -> bool {
    types.iter().any(|t| {
        let t = pasteboard::modern(t);
        have.iter().any(|h| obuntu_abi_foundation::uttypes::conforms(h, t) || t == "public.data" || t == "public.item")
    })
}
/// The view or window at a point that takes what is dragged.
fn target_at(win: usize, p: CGPoint) -> Id {
    let have = pasteboard::kinds_on(board());
    let mut v = crate::input::hit(win, p) as usize;
    while v != 0 {
        let Some((types, up)) = store().lock().unwrap().views.get(&v).map(|s| (s.dragged_types.clone(), s.superview)) else { break };
        let o = v as Id;
        let by_itself = types.is_empty() && is_a(o, "NSTextView") && asks(o, "isEditable", &[]);
        if takes(&types, &have) || by_itself && takes(&["public.utf8-plain-text".into(), "public.file-url".into()], &have) {
            return o;
        }
        v = up;
    }
    let known = windows().lock().unwrap().get(&win).map(|w| (w.dragged_types.clone(), w.delegate));
    let Some((_, delegate)) = known.filter(|(t, _)| takes(t, &have)) else { return NIL };
    // A window has its delegate answer for it.
    if responds(win as Id, "performDragOperation:") { win as Id } else { delegate as Id }
}
/// What is told of the drag: `NSDraggingInfo`.
fn info(win: usize, p: CGPoint, allowed: usize) -> Id {
    let (i, o) = (info_object(), out());
    set_place(i, p);
    props::store(i, "draggingDestinationWindow", Kind::Assign, win as u64);
    props::store(i, "draggingSourceOperationMask", Kind::Int, allowed as u64);
    props::store(i, "draggingPasteboard", Kind::Strong, board() as u64);
    props::store(i, "draggingSource", Kind::Strong, o.as_ref().map_or(0, |o| o.source.get() as u64));
    if let Some(o) = o {
        props::store(i, "draggingSequenceNumber", Kind::Int, props::load(o.session.get(), "draggingSequenceNumber"));
    }
    i
}
/// What may be done with it, given the keys that are held.
fn allowed(host: usize) -> usize {
    let mask = match out() {
        Some(o) => mask_of(o.source.get(), o.session.get(), true),
        None => {
            let a = windows().lock().unwrap().get(&host).and_then(|w| w.wayland.as_ref()).map_or(COPY, |w| w.drag_allows());
            (if a & COPY != 0 { COPIES | LINKS | GENERIC } else { 0 }) | if a & MOVE != 0 { MOVES | GENERIC } else { 0 }
        }
    };
    const CONTROL: usize = 1 << 18;
    const OPTION: usize = 1 << 19;
    const COMMAND: usize = 1 << 20;
    let held = crate::input::flags();
    let of = |k: usize| held & k != 0;
    let kept = if of(CONTROL) { mask & LINKS } else if of(OPTION) { mask & COPIES } else if of(COMMAND) { mask & (GENERIC | MOVES) } else { mask };
    // Keys that ask for what may not be done change nothing.
    if kept == 0 { mask } else { kept }
}
/// Something is dragged to a point of a host, from its top left.
fn moved(host: usize, x: f64, y: f64) {
    let (win, wx, wy) = crate::panels::under(host, x, y).unwrap_or((host, x, y));
    let Some(height) = windows().lock().unwrap().get(&win).map(|w| w.frame.size.height) else { return };
    let p = CGPoint { x: wx, y: height - wy };
    if let Some(o) = OUT.lock().unwrap().as_mut() {
        o.at = (x, y);
    }
    if let Some(o) = out() {
        set_place(o.session.get(), on_screen(win, p));
        to_source(o.source.get(), "draggingSession:movedToPoint:", o.session.get(), on_screen(win, p), &[]);
        if let Some(w) = windows().lock().unwrap().get_mut(&host).filter(|_| !o.carried) {
            w.dirty = true;
        }
    }
    let may = allowed(host);
    let i = info(win, p, may);
    let t = target_at(win, p);
    let before = OVER.lock().unwrap().clone().unwrap_or_default();
    let ask = |m: &str| send(t, m, &[i as usize]) as usize;
    let does = if t.is_null() {
        0
    } else if before.target.get() != t {
        if responds(t, "draggingEntered:") { ask("draggingEntered:") } else { 0 }
    } else if responds(t, "draggingUpdated:") {
        ask("draggingUpdated:")
    } else {
        before.does
    };
    if before.target.get() != t && responds(before.target.get(), "draggingExited:") {
        send(before.target.get(), "draggingExited:", &[i as usize]);
    }
    let does = does & may;
    *OVER.lock().unwrap() = Some(Over { target: Held::new(t), does });
    let mut map = windows().lock().unwrap();
    if let Some(w) = map.get_mut(&host).and_then(|w| w.wayland.as_mut()) {
        let kinds = w.drag_types();
        let kind = kinds.first().map(String::as_str).filter(|_| does != 0);
        // Where both would do, what is dragged is copied from another program and moved in one's own.
        let moves = does & MOVES != 0 && (does & COPIES == 0 || w.is_dragging());
        if let Err(e) = w.answer_drag(kind, if does == 0 { 0 } else if moves { MOVE } else { COPY }) {
            eprintln!("[AppKit] a drag could not be answered: {e}");
        }
    }
}
fn left() {
    let Some(o) = OVER.lock().unwrap().take() else { return };
    if responds(o.target.get(), "draggingExited:") {
        send(o.target.get(), "draggingExited:", &[info_object() as usize]);
    }
}
/// It is let go of. What was done with it comes back; 0 is nothing.
fn dropped(host: usize) -> usize {
    let Some(o) = OVER.lock().unwrap().take() else { return 0 };
    let t = o.target.get();
    if t.is_null() {
        return 0;
    }
    let i = info_object();
    props::store(i, "draggingSourceOperationMask", Kind::Int, allowed(host) as u64);
    if o.does == 0 {
        if responds(t, "draggingExited:") {
            send(t, "draggingExited:", &[i as usize]);
        }
        return 0;
    }
    let ready = !responds(t, "prepareForDragOperation:") || asks(t, "prepareForDragOperation:", &[i as usize]);
    let taken = ready && responds(t, "performDragOperation:") && asks(t, "performDragOperation:", &[i as usize]);
    if taken && responds(t, "concludeDragOperation:") {
        send(t, "concludeDragOperation:", &[i as usize]);
    }
    if responds(t, "draggingEnded:") {
        send(t, "draggingEnded:", &[i as usize]);
    }
    if !taken {
        return 0;
    }
    // The one thing that was done, of several that would have been right.
    [MOVES, COPIES, LINKS, GENERIC, DELETES].into_iter().find(|b| o.does & b != 0 && (*b != MOVES || out().is_some() || o.does & COPIES == 0)).unwrap_or(o.does)
}
/// The one object that is told of drags; it still says where the pointer was last.
fn info_object() -> Id {
    static INFO: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *INFO.get_or_init(|| send(send(class("_ObuntuDraggingInfo"), "alloc", &[]), "init", &[]) as usize) as Id
}

/// Takes the compositor's word of drags; false if it is about something else.
pub(crate) fn told(host: usize, ev: &WaylandEvent) -> bool {
    match ev {
        WaylandEvent::DragEnter { x, y } => {
            if out().is_none() {
                pasteboard::load_drag(board(), host);
            }
            moved(host, *x, *y);
        }
        WaylandEvent::DragMotion { x, y } => moved(host, *x, *y),
        WaylandEvent::DragLeave => {
            left();
            if let Some(w) = windows().lock().unwrap().get_mut(&host).and_then(|w| w.wayland.as_mut()) {
                let _ = w.end_drop(false);
            }
        }
        WaylandEvent::DragDrop => {
            let does = dropped(host);
            if let Some(o) = OUT.lock().unwrap().as_mut() {
                o.done = Some(does);
            }
            if let Some(w) = windows().lock().unwrap().get_mut(&host).and_then(|w| w.wayland.as_mut()) {
                if let Err(e) = w.end_drop(does != 0) {
                    eprintln!("[AppKit] a drop could not be finished: {e}");
                }
            }
        }
        WaylandEvent::DragDone { action } => {
            left();
            let own = out().and_then(|o| o.done);
            ended(own.unwrap_or(if *action == 0 { 0 } else if *action & MOVE != 0 { MOVES } else { COPIES }));
        }
        _ => return false,
    }
    true
}
/// Follows the pointer with something dragged in a window that is not on a screen; false if
/// the event is of no use to it.
pub(crate) fn follow(host: usize, ev: &WaylandEvent) -> bool {
    const ESCAPE: u32 = 1;
    match ev {
        WaylandEvent::PointerMotion { x, y } | WaylandEvent::PointerEnter { x, y } => moved(host, *x, *y),
        WaylandEvent::PointerButton { pressed: false, .. } => {
            crate::input::let_go_of_buttons();
            let does = dropped(host);
            ended(does);
        }
        WaylandEvent::Key(k) if k.pressed && k.keycode == ESCAPE => {
            crate::input::let_go_of_buttons();
            left();
            ended(0);
        }
        _ => return false,
    }
    true
}
/// Draws what is dragged into the picture of a window that is not on a screen.
/// Whether what is dragged is drawn in a window.
pub(crate) fn is_over(host: usize) -> bool {
    out().is_some_and(|o| o.host == host && !o.carried)
}
pub(crate) fn draw_over(host: usize, c: &mut CGContext) {
    let Some(o) = out().filter(|o| o.host == host && !o.carried) else { return };
    if let Some(p) = &o.picture {
        let scale = obuntu_bridge_wayland::window_scale().max(1) as f64;
        c.draw_image(CGRect::new(o.at.0 - o.grip.0, o.at.1 - o.grip.1, p.width as f64 / scale, p.height as f64 / scale), p);
    }
}

// ---------------------------------------------------------------- Messages

extern "C-unwind" fn v_begin(v: Id, _: Sel, items: Id, event: Id, source: Id) -> Id {
    begin(v, items, event, source)
}
/// The older way: a picture, and a board that is filled already.
extern "C-unwind" fn v_drag_image(v: Id, _: Sel, image: Id, at: CGPoint, _offset: CGSize, event: Id, b: Id, source: Id, _back: bool) {
    if out().is_some() {
        return;
    }
    let own = board();
    if b != own {
        send(own, "clearContents", &[]);
        send(own, "writeObjects:", &[send(b, "pasteboardItems", &[]) as usize]);
    }
    let session = objc_autorelease(send(send(class("NSDraggingSession"), "alloc", &[]), "init", &[]));
    let s = crate::drawing::image_size(image);
    let y = if crate::state::view_is_flipped(v as usize) { at.y - s.height } else { at.y };
    let given = crate::image::image_bitmap(image as usize).filter(|i| i.1 >= 0x1000).map(|(size, img)| {
        let img = unsafe { &*(img as *const CGImage) }.clone();
        let scale = (img.width as f64 / size.0.max(1.0)).round().max(1.0) as u32;
        (img, CGRect::new(at.x, y, s.width, s.height), scale)
    });
    begin_with(v, &[], event, source, session, given);
}
/// The pixels of an image, by its size in points.
pub(crate) fn pixels_of(image: Id) -> Option<((f64, f64), Vec<u8>, u32, u32)> {
    let (size, img) = crate::image::image_bitmap(image as usize).filter(|i| i.1 >= 0x1000)?;
    // SAFETY: the image's own bitmap, which it keeps.
    let img = unsafe { &*(img as *const CGImage) };
    Some((size, img.rgba.to_vec(), img.width, img.height))
}
extern "C-unwind" fn di_init(i: Id, _: Sel, writer: Id) -> Id {
    let i = send(i, "init", &[]);
    props::store(i, "item", Kind::Strong, writer as u64);
    i
}
#[derive(Default)]
struct Area(CGRect);
extern "C-unwind" fn area(o: Id, _: Sel) -> CGRect {
    with::<Area, _>(props::companion::<Area>(o, "area"), |a| a.0)
}
extern "C-unwind" fn set_area(o: Id, _: Sel, r: CGRect) {
    with::<Area, _>(props::companion::<Area>(o, "area"), |a| a.0 = r);
}
extern "C-unwind" fn di_set_both(i: Id, s: Sel, r: CGRect, contents: Id) {
    set_area(i, s, r);
    let c = component(text("icon"));
    set_area(c, s, CGRect::new(0.0, 0.0, r.size.width, r.size.height));
    props::store(c, "contents", Kind::Strong, contents as u64);
    let all = array(vec![c]);
    props::store(i, "components", Kind::Strong, if contents.is_null() { 0 } else { all as u64 });
}
extern "C-unwind" fn di_components(i: Id, _: Sel) -> Id {
    let known = props::load(i, "components") as Id;
    if !known.is_null() {
        return known;
    }
    // Made when they are wanted, by the app.
    let made = call(props::load(i, "imageComponentsProvider") as Id, &[]) as Id;
    props::store(i, "components", Kind::Strong, made as u64);
    made
}
extern "C-unwind" fn di_set_provider(i: Id, _: Sel, block: Id) {
    props::store(i, "imageComponentsProvider", Kind::Strong, keep_block(block).get() as u64);
    props::store(i, "components", Kind::Strong, 0);
}
fn component(key: Id) -> Id {
    let c = objc_autorelease(send(send(class("NSDraggingImageComponent"), "alloc", &[]), "init", &[]));
    props::store(c, "key", Kind::Copy, key as u64);
    c
}
extern "C-unwind" fn dc_with(_: Id, _: Sel, key: Id) -> Id {
    component(key)
}
extern "C-unwind" fn dc_init(c: Id, _: Sel, key: Id) -> Id {
    let c = send(c, "init", &[]);
    props::store(c, "key", Kind::Copy, key as u64);
    c
}
/// The items dragged, one at a time, as objects of the classes asked for.
extern "C-unwind" fn each_item(o: Id, _: Sel, _options: usize, over: Id, classes: Id, search: Id, block: Id) {
    let b = send(o, "draggingPasteboard", &[]);
    let all = list(send(b, "readObjectsForClasses:options:", &[classes as usize, search as usize]));
    let mut stop = 0u8;
    for (n, x) in all.into_iter().enumerate() {
        let i = objc_autorelease(di_init(send(class("NSDraggingItem"), "alloc", &[]), std::ptr::null(), x));
        let p = place(o, std::ptr::null());
        let p = if over.is_null() { p } else { convert_point(p, 0, over as usize) };
        set_area(i, std::ptr::null(), CGRect::new(p.x, p.y, 32.0, 32.0));
        call(block, &[i as u64, n as u64, &mut stop as *mut u8 as u64]);
        if stop != 0 {
            break;
        }
    }
}
extern "C-unwind" fn nothing(_: Id, _: Sel) {}
extern "C-unwind" fn nothing_at(_: Id, _: Sel, _: CGPoint) {}
extern "C-unwind" fn image_place(o: Id, s: Sel) -> CGPoint {
    let p = place(o, s);
    let grip = out().map_or((0.0, 0.0), |o| o.grip);
    CGPoint { x: p.x - grip.0, y: p.y + grip.1 }
}

// Text dropped on a text view goes in where it is let go of.

extern "C-unwind" fn tx_over(v: Id, _: Sel, i: Id) -> usize {
    let may = number(i, "draggingSourceOperationMask");
    let p = convert_point(place(i, std::ptr::null()), 0, v as usize);
    let at = index_at(v, p);
    send_range(v, "setSelectedRange:", at);
    // Its own text is moved in it, and other text is copied.
    if send(i, "draggingSource", &[]) == v && may & MOVES != 0 { MOVES } else { may & (COPIES | GENERIC) }
}
fn index_at(v: Id, p: CGPoint) -> usize {
    let m = "characterIndexForInsertionAtPoint:";
    call_c_fp(method(v, m), &[v as u64, intern_sel(m) as u64], &[p.x, p.y]) as usize
}
fn send_range(v: Id, m: &str, at: usize) {
    send(v, m, &[at, 0]);
}
extern "C-unwind" fn tx_drop(v: Id, _: Sel, i: Id) -> bool {
    let b = send(i, "draggingPasteboard", &[]);
    let mut said = string(send(b, "stringForType:", &[text("public.utf8-plain-text") as usize]));
    if said.is_none() {
        // Files are written as where they are.
        let files = list(send(b, "readObjectsForClasses:options:", &[array(vec![class("NSURL")]) as usize, 0]));
        let paths: Vec<String> = files.into_iter().filter_map(|u| string(send(u, "path", &[]))).collect();
        said = (!paths.is_empty()).then(|| paths.join("\n"));
    }
    let Some(said) = said else { return false };
    let p = convert_point(place(i, std::ptr::null()), 0, v as usize);
    send_range(v, "setSelectedRange:", index_at(v, p));
    send(v, "insertText:", &[text(&said) as usize]);
    send(send(v, "window", &[]), "makeFirstResponder:", &[v as usize]);
    true
}

/// A picture of a view as it is, to be dragged.
pub(crate) fn picture_of(v: Id) -> Id {
    let size = view_bounds_rect(v as usize).size;
    let scale = obuntu_bridge_wayland::window_scale().max(1);
    let (w, h) = (size.width.ceil().clamp(1.0, 4096.0) as u32 * scale, size.height.ceil().clamp(1.0, 4096.0) as u32 * scale);
    let mut c = CGContext::new(w, h);
    c.scale_ctm(scale as f64, scale as f64);
    crate::state::render_view_tree(v as usize, &mut c);
    let i = send(class("NSImage"), "alloc", &[]);
    objc_autorelease(crate::image::init_image_from_rgba(i, w, h, c.pixels().to_vec(), size))
}
/// A dragging item for something in a view, that looks as that does.
pub(crate) fn item_for(writer: Id, shown: Id, over: Id) -> Id {
    let i = objc_autorelease(di_init(send(class("NSDraggingItem"), "alloc", &[]), std::ptr::null(), writer));
    if !shown.is_null() {
        let r = convert_rect(view_bounds_rect(shown as usize), shown as usize, over as usize);
        di_set_both(i, std::ptr::null(), r, picture_of(shown));
    }
    i
}
/// Whether the pointer went far enough from where it was pressed to be dragging.
pub(crate) fn far(from: CGPoint, to: CGPoint) -> bool {
    const FAR: f64 = 4.0;
    (from.x - to.x).hypot(from.y - to.y) > FAR
}
/// Where a drag is, in a view.
pub(crate) fn place_in(i: Id, v: Id) -> CGPoint {
    let m = "draggingLocation";
    let (x, y) = obuntu_abi_darwin::guest_call::call_c_for_pair(method(i, m), &[i as u64, intern_sel(m) as u64], &[]);
    convert_point(CGPoint { x, y }, 0, v as usize)
}
/// The board an app writes what it drags on.
pub(crate) fn fresh_board() -> Id {
    let b = board();
    send(b, "clearContents", &[]);
    b
}
/// Begins with what is on the board, looking like some views.
pub(crate) fn begin_written(v: Id, shown: &[Id], event: Id, source: Id) {
    if out().is_some() {
        return;
    }
    let items: Vec<Id> = shown.iter().map(|&s| item_for(NIL, s, v)).collect();
    let session = objc_autorelease(send(send(class("NSDraggingSession"), "alloc", &[]), "init", &[]));
    begin_with(v, &items, event, source, session, None);
}

/// A line or a frame that shows where something would go, over all in a view.
pub(crate) fn mark(v: Id, r: Option<(CGRect, bool)>) {
    let known = props::load(v, "dropMark") as Id;
    let Some((r, on)) = r else {
        if !known.is_null() {
            send(known, "removeFromSuperview", &[]);
            props::store(v, "dropMark", Kind::Strong, 0);
        }
        return;
    };
    let m = if known.is_null() {
        let m = objc_autorelease(send(send(class("_ObuntuDropMark"), "alloc", &[]), "init", &[]));
        store().lock().unwrap().views.insert(m as usize, crate::state::ViewState::new(crate::state::ViewKind::Plain, r));
        props::store(v, "dropMark", Kind::Strong, m as u64);
        m
    } else {
        known
    };
    props::store(m, "on", Kind::Int, on as u64);
    if view(m).is_some_and(|x| x.superview != v as usize) {
        crate::views::view_add_subview(v, m);
    }
    crate::views::set_view_frame(m, r);
    crate::views::mark_window_of_view_dirty(v as usize);
}
extern "C-unwind" fn mark_draw(m: Id, _: Sel, _: CGRect) {
    let Some(c) = crate::drawing::context() else { return };
    let r = view_bounds_rect(m as usize);
    let accent = crate::drawing::colour(send(class("NSColor"), "controlAccentColor", &[]));
    if props::load(m, "on") == 0 {
        c.gstate.fill_color = accent;
        return c.fill_rect(r);
    }
    c.gstate.stroke_color = accent;
    c.set_line_width(2.0);
    c.stroke_rect(CGRect::new(1.0, 1.0, r.size.width - 2.0, r.size.height - 2.0));
}
/// It is never what is hit.
extern "C-unwind" fn mark_hit(_: Id, _: Sel, _: CGPoint) -> Id {
    NIL
}

pub(crate) fn register() {
    use obuntu_abi_foundation::payload::{override_class_method, override_method, subclass};
    let replace = |c: Id, l: &[(&str, P)]| l.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    let has = |c: Id, kind: Kind, keys: &[(&'static str, u64)]| keys.iter().for_each(|&(k, usual)| props::property(c as *mut _, k, kind, None, usual));
    replace(class("NSView"), &[
        ("beginDraggingSessionWithItems:event:source:", v_begin as P),
        ("dragImage:at:offset:event:pasteboard:source:slideBack:", v_drag_image as P),
    ]);
    let s = subclass("NSDraggingSession", "NSObject");
    has(s, Kind::Strong, &[("draggingPasteboard", 0)]);
    has(s, Kind::Int, &[("draggingSequenceNumber", 0), ("draggingFormation", 0), ("animatesToStartingPositionsOnCancelOrFail", 1), ("draggingLeaderIndex", 0)]);
    replace(s, &[("draggingLocation", place as P), ("enumerateDraggingItemsWithOptions:forView:classes:searchOptions:usingBlock:", each_item as P)]);
    let i = subclass("_ObuntuDraggingInfo", "NSObject");
    has(i, Kind::Assign, &[("draggingDestinationWindow", 0)]);
    has(i, Kind::Strong, &[("draggingPasteboard", 0), ("draggingSource", 0), ("draggedImage", 0)]);
    has(i, Kind::Int, &[("draggingSourceOperationMask", 0), ("draggingSequenceNumber", 0), ("draggingFormation", 0), ("animatesToDestination", 0), ("numberOfValidItemsForDrop", 1), ("springLoadingHighlight", 0)]);
    replace(i, &[
        ("draggingLocation", place as P), ("draggedImageLocation", image_place as P), ("slideDraggedImageTo:", nothing_at as P), ("resetSpringLoading", nothing as P),
        ("enumerateDraggingItemsWithOptions:forView:classes:searchOptions:usingBlock:", each_item as P),
    ]);
    let d = subclass("NSDraggingItem", "NSObject");
    has(d, Kind::Strong, &[("item", 0)]);
    replace(d, &[
        ("initWithPasteboardWriter:", di_init as P), ("draggingFrame", area as P), ("setDraggingFrame:", set_area as P), ("setDraggingFrame:contents:", di_set_both as P),
        ("imageComponents", di_components as P), ("setImageComponentsProvider:", di_set_provider as P),
    ]);
    let c = subclass("NSDraggingImageComponent", "NSObject");
    has(c, Kind::Copy, &[("key", 0)]);
    has(c, Kind::Strong, &[("contents", 0)]);
    replace(c, &[("initWithKey:", dc_init as P), ("frame", area as P), ("setFrame:", set_area as P)]);
    override_class_method(c as *mut _, "draggingImageComponentWithKey:", dc_with as P);
    replace(class("NSTextView"), &[("draggingEntered:", tx_over as P), ("draggingUpdated:", tx_over as P), ("performDragOperation:", tx_drop as P)]);
    let m = subclass("_ObuntuDropMark", "NSView");
    replace(m, &[("drawRect:", mark_draw as P), ("hitTest:", mark_hit as P)]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::{make_view_with_frame, view_add_subview};
    use std::sync::Mutex as M;

    static SAID: M<Vec<String>> = M::new(Vec::new());
    fn say(s: impl Into<String>) {
        SAID.lock().unwrap().push(s.into());
    }
    extern "C-unwind" fn writer(_: Id, _: Sel, _: Id, r: usize) -> Id {
        text(&format!("Row {r}"))
    }
    extern "C-unwind" fn rows(_: Id, _: Sel, _: Id) -> usize {
        5
    }
    extern "C-unwind" fn value(_: Id, _: Sel, _: Id, _: Id, r: usize) -> Id {
        writer(NIL, std::ptr::null(), NIL, r)
    }
    extern "C-unwind" fn validate(_: Id, _: Sel, _: Id, i: Id, r: usize, how: usize) -> usize {
        say(format!("may {r} {how}"));
        number(i, "draggingSourceOperationMask") & MOVES
    }
    extern "C-unwind" fn accept(_: Id, _: Sel, _: Id, i: Id, r: usize, _: usize) -> bool {
        let b = send(i, "draggingPasteboard", &[]);
        say(format!("took {} at {r}", string(send(b, "stringForType:", &[text("public.utf8-plain-text") as usize])).unwrap_or_default()));
        true
    }
    extern "C-unwind" fn end(_: Id, _: Sel, _: Id, _: Id, _: CGPoint, does: usize) {
        say(format!("ended {does}"));
    }

    #[test]
    fn a_row_is_dragged_to_another_place_in_its_table() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        crate::init_appkit_classes();
        let c = obuntu_abi_foundation::payload::subclass("TestDrags", "NSObject");
        methods(c, &[
            ("numberOfRowsInTableView:", rows as P),
            ("tableView:objectValueForTableColumn:row:", value as P),
            ("tableView:pasteboardWriterForRow:", writer as P),
            ("tableView:validateDrop:proposedRow:proposedDropOperation:", validate as P),
            ("tableView:acceptDrop:row:dropOperation:", accept as P),
            ("tableView:draggingSession:endedAtPoint:operation:", end as P),
        ]);
        let d = send(send(c, "alloc", &[]), "init", &[]);
        let win = crate::window::create_window("drags", 200, 200);
        let content = make_view_with_frame(CGRect::new(0.0, 0.0, 200.0, 200.0));
        send(win, "setContentView:", &[content as usize]);
        let t = send(send(class("NSTableView"), "alloc", &[]), "init", &[]);
        let scroll = send(send(class("NSScrollView"), "alloc", &[]), "init", &[]);
        view_add_subview(content, scroll);
        crate::views::set_view_frame(scroll, CGRect::new(0.0, 0.0, 200.0, 200.0));
        send(scroll, "setDocumentView:", &[t as usize]);
        let column = send(send(class("NSTableColumn"), "alloc", &[]), "initWithIdentifier:", &[text("a") as usize]);
        send(t, "addTableColumn:", &[column as usize]);
        send(t, "registerForDraggedTypes:", &[array(vec![text("NSStringPboardType")]) as usize]);
        send(t, "setDataSource:", &[d as usize]);
        send(t, "layout", &[]);
        let go = |ev: WaylandEvent| {
            crate::input::handle(win as usize, 200.0, &ev);
            loop {
                let e = crate::events::take_queued_event(u64::MAX, true);
                if e.is_null() {
                    break;
                }
                send(win, "sendEvent:", &[e as usize]);
            }
        };
        // Rows are 19 apart, from the top.
        let to = |x: f64, y: f64| WaylandEvent::PointerMotion { x, y };
        let press = |pressed| WaylandEvent::PointerButton { button: 0x110, pressed };
        go(to(20.0, 28.0));
        go(press(true));
        go(to(20.0, 40.0));
        assert!(is_followed_here(), "it is being dragged");
        go(to(20.0, 78.0));
        assert_ne!(props::load(t, "dropMark"), 0);
        go(press(false));
        let said = std::mem::take(&mut *SAID.lock().unwrap());
        assert_eq!(said[said.len() - 3..], ["may 4 1", "took Row 1 at 4", "ended 16"]);
        assert!(!is_followed_here() && props::load(t, "dropMark") == 0);
        // Escape ends it with nothing done.
        go(to(20.0, 28.0));
        go(press(true));
        go(to(20.0, 60.0));
        go(WaylandEvent::Key(obuntu_bridge_wayland::KeyInput { keycode: 1, pressed: true, ..Default::default() }));
        assert_eq!(SAID.lock().unwrap().last().map(String::as_str), Some("ended 0"));
    }
}
