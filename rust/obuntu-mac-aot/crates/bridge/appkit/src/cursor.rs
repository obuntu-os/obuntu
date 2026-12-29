//! `NSCursor` and cursor rectangles, shown with the desktop's own pointer theme.

use crate::extra_classes::{override_class_method as add_class_method, override_method as add_method};
use obuntu_abi_objc::runtime::{class_createInstance, objc_getClass, objc_msgSend, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGPoint, CGRect};
use obuntu_bridge_wayland::window::{set_cursor, Cursor};
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::sync::Mutex;

/// Every cursor the class offers, by selector.
const NAMED: [(&str, Cursor); 21] = [
    ("arrowCursor", Cursor::Arrow),
    ("IBeamCursor", Cursor::Text),
    ("IBeamCursorForVerticalLayout", Cursor::VerticalText),
    ("pointingHandCursor", Cursor::PointingHand),
    ("closedHandCursor", Cursor::ClosedHand),
    ("openHandCursor", Cursor::OpenHand),
    ("crosshairCursor", Cursor::Crosshair),
    ("resizeLeftCursor", Cursor::Left),
    ("resizeRightCursor", Cursor::Right),
    ("resizeLeftRightCursor", Cursor::LeftRight),
    ("resizeUpCursor", Cursor::Up),
    ("resizeDownCursor", Cursor::Down),
    ("resizeUpDownCursor", Cursor::UpDown),
    ("operationNotAllowedCursor", Cursor::NotAllowed),
    ("dragLinkCursor", Cursor::Link),
    ("dragCopyCursor", Cursor::Copy),
    ("contextualMenuCursor", Cursor::ContextMenu),
    ("zoomInCursor", Cursor::ZoomIn),
    ("zoomOutCursor", Cursor::ZoomOut),
    ("_windowResizeNorthEastSouthWestCursor", Cursor::DiagonalUp),
    ("_windowResizeNorthWestSouthEastCursor", Cursor::DiagonalDown),
];

#[derive(Default)]
struct Cursors {
    shapes: HashMap<usize, Cursor>,
    /// Those an app drew.
    pictures: HashMap<usize, std::sync::Arc<obuntu_bridge_wayland::window::Picture>>,
    named: HashMap<&'static str, usize>,
    /// Cursors pushed, then the current one last.
    stack: Vec<usize>,
    hidden: usize,
    hidden_until_moved: bool,
    /// Cursor rectangles of each view: where, and which cursor.
    rects: HashMap<usize, Vec<(CGRect, usize)>>,
    /// The view whose rectangle set the current cursor.
    from_rect: bool,
}

static CURSORS: Mutex<Option<Cursors>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Cursors) -> R) -> R {
    let mut g = CURSORS.lock().unwrap();
    let c = g.get_or_insert_with(Default::default);
    let r = f(c);
    let own = c.stack.last().and_then(|o| c.pictures.get(o)).cloned();
    obuntu_bridge_wayland::window::set_cursor_picture(own);
    let shape = c.stack.last().and_then(|o| c.shapes.get(o)).copied().unwrap_or(Cursor::Arrow);
    set_cursor(if c.hidden > 0 || c.hidden_until_moved { Cursor::Hidden } else { shape });
    r
}

/// The pointer is an app's picture from now on.
pub(crate) fn own_picture(cursor: *mut c_void, image: *mut c_void, hot: CGPoint) {
    let Some((size, rgba, w, h)) = crate::dragging::pixels_of(image) else { return };
    let scale = ((w as f64 / size.0.max(1.0)).round() as u32).max(1);
    let p = obuntu_bridge_wayland::window::Picture { rgba, width: w, height: h, scale, at: (hot.x.round() as i32, hot.y.round() as i32) };
    with(|c| c.pictures.insert(cursor as usize, std::sync::Arc::new(p)));
}
fn named(selector: &'static str, shape: Cursor) -> *mut c_void {
    with(|c| {
        if let Some(&o) = c.named.get(selector) {
            return o;
        }
        let o = class_createInstance(objc_getClass(c"NSCursor".as_ptr()), 0) as usize;
        c.shapes.insert(o, shape);
        c.named.insert(selector, o);
        o
    }) as *mut c_void
}

extern "C-unwind" fn class_cursor<const N: usize>(_: *mut c_void, _: *const c_char) -> *mut c_void {
    named(NAMED[N].0, NAMED[N].1)
}

extern "C-unwind" fn current(cls: *mut c_void, sel: *const c_char) -> *mut c_void {
    match with(|c| c.stack.last().copied()) {
        Some(o) => o as *mut c_void,
        None => class_cursor::<0>(cls, sel),
    }
}

fn replace_top(c: &mut Cursors, cursor: usize) {
    c.stack.pop();
    c.stack.push(cursor);
}

extern "C-unwind" fn set(obj: *mut c_void, _: *const c_char) {
    with(|c| {
        c.from_rect = false;
        replace_top(c, obj as usize);
    });
}
extern "C-unwind" fn push(obj: *mut c_void, _: *const c_char) {
    with(|c| {
        if c.stack.is_empty() {
            c.stack.push(0);
        }
        c.stack.push(obj as usize);
    });
}
/// `+pop` and `-pop`: back to the cursor before the last push.
extern "C-unwind" fn pop(_: *mut c_void, _: *const c_char) {
    with(|c| {
        if c.stack.len() > 1 {
            c.stack.pop();
        }
    });
}
extern "C-unwind" fn hide(_: *mut c_void, _: *const c_char) {
    with(|c| c.hidden += 1);
}
extern "C-unwind" fn unhide(_: *mut c_void, _: *const c_char) {
    with(|c| c.hidden = c.hidden.saturating_sub(1));
}
extern "C-unwind" fn set_hidden_until_moved(_: *mut c_void, _: *const c_char, hidden: bool) {
    with(|c| c.hidden_until_moved = hidden);
}

// --- Cursor rectangles ---

extern "C-unwind" fn add_rect(view: *mut c_void, _: *const c_char, r: CGRect, cursor: *mut c_void) {
    if !cursor.is_null() {
        with(|c| c.rects.entry(view as usize).or_default().push((r, cursor as usize)));
    }
}
extern "C-unwind" fn remove_rect(view: *mut c_void, _: *const c_char, r: CGRect, cursor: *mut c_void) {
    let same = |a: CGRect| (a.origin.x, a.origin.y, a.size.width, a.size.height) == (r.origin.x, r.origin.y, r.size.width, r.size.height);
    with(|c| {
        if let Some(v) = c.rects.get_mut(&(view as usize)) {
            v.retain(|&(a, k)| !(k == cursor as usize && same(a)));
        }
    });
}
extern "C-unwind" fn discard_rects(view: *mut c_void, _: *const c_char) {
    with(|c| c.rects.insert(view as usize, Vec::new()));
}
/// What views do on `resetCursorRects` unless they say otherwise: they have none.
extern "C-unwind" fn reset_rects(_: *mut c_void, _: *const c_char) {}

fn send(obj: usize, sel: &str) -> usize {
    objc_msgSend(obj as *mut c_void, intern_sel(sel), 0, 0, 0, 0) as usize
}

/// `-[NSWindow invalidateCursorRectsForView:]`: asked for again when next needed.
extern "C-unwind" fn invalidate_for_view(_: *mut c_void, _: *const c_char, view: *mut c_void) {
    with(|c| c.rects.remove(&(view as usize)));
}
extern "C-unwind" fn window_reset_rects(_: *mut c_void, _: *const c_char) {
    with(|c| c.rects.clear());
}

/// The pointer moved over `view`, at `at` in its window: shows the cursor of the rectangle
/// it is in, its own or that of a view around it, and the arrow again once it has left.
pub fn pointer_moved(view: *mut c_void, at: CGPoint) {
    with(|c| c.hidden_until_moved = false);
    let mut v = view as usize;
    let mut found = None;
    while v != 0 && found.is_none() && crate::state::store().lock().unwrap().views.contains_key(&v) {
        if !with(|c| c.rects.contains_key(&v)) {
            with(|c| c.rects.insert(v, Vec::new()));
            send(v, "resetCursorRects");
        }
        let p = crate::views::convert_point(at, 0, v);
        found = with(|c| {
            let inside = |r: &CGRect| p.x >= r.origin.x && p.y >= r.origin.y && p.x < r.origin.x + r.size.width && p.y < r.origin.y + r.size.height;
            c.rects.get(&v)?.iter().rev().find(|(r, _)| inside(r)).map(|&(_, k)| k)
        });
        v = send(v, "superview");
    }
    match found {
        Some(k) => with(|c| {
            c.from_rect = true;
            replace_top(c, k);
        }),
        // A cursor the app set itself stays.
        None if with(|c| c.from_rect) => {
            let arrow = named(NAMED[0].0, NAMED[0].1) as usize;
            with(|c| {
                c.from_rect = false;
                replace_top(c, arrow);
            });
        }
        None => {}
    }
}

macro_rules! add_named {
    ($cls:expr, $($n:literal)*) => { $(add_class_method($cls, NAMED[$n].0, class_cursor::<$n> as *const c_void);)* };
}

pub fn register() {
    let class = |n: &std::ffi::CStr| objc_getClass(n.as_ptr()) as *mut ObjcClass;
    let cursor = class(c"NSCursor");
    add_named!(cursor, 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20);
    for sel in ["currentCursor", "currentSystemCursor"] {
        add_class_method(cursor, sel, current as *const c_void);
    }
    add_class_method(cursor, "hide", hide as *const c_void);
    add_class_method(cursor, "unhide", unhide as *const c_void);
    add_class_method(cursor, "pop", pop as *const c_void);
    add_class_method(cursor, "setHiddenUntilMouseMoves:", set_hidden_until_moved as *const c_void);
    // The desktop's own shapes for what macOS keeps to itself or names otherwise.
    macro_rules! also {
        ($($n:literal $shape:ident)*) => { $({
            extern "C-unwind" fn f(_: *mut c_void, _: *const c_char) -> *mut c_void {
                named($n, Cursor::$shape)
            }
            add_class_method(cursor, $n, f as *const c_void);
        })* };
    }
    also!("_helpCursor" Help "_windowResizeEastWestCursor" LeftRight "_windowResizeNorthSouthCursor" UpDown "columnResizeCursor" LeftRight "rowResizeCursor" UpDown "disappearingItemCursor" Arrow);
    add_method(cursor, "set", set as *const c_void);
    add_method(cursor, "push", push as *const c_void);
    add_method(cursor, "pop", pop as *const c_void);
    let view = class(c"NSView");
    add_method(view, "addCursorRect:cursor:", add_rect as *const c_void);
    add_method(view, "removeCursorRect:cursor:", remove_rect as *const c_void);
    add_method(view, "discardCursorRects", discard_rects as *const c_void);
    add_method(view, "resetCursorRects", reset_rects as *const c_void);
    let window = class(c"NSWindow");
    add_method(window, "invalidateCursorRectsForView:", invalidate_for_view as *const c_void);
    add_method(window, "resetCursorRects", window_reset_rects as *const c_void);
    add_method(window, "discardCursorRects", window_reset_rects as *const c_void);
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_bridge_wayland::window::cursor;

    #[test]
    fn cursors_stack_hide_and_follow_rectangles() {
        crate::init_appkit_classes();
        let class = objc_getClass(c"NSCursor".as_ptr()) as usize;
        let beam = send(class, "IBeamCursor");
        assert_eq!(send(class, "IBeamCursor"), beam);
        assert_ne!(send(class, "arrowCursor"), beam);
        send(send(class, "arrowCursor"), "set");
        send(beam, "push");
        assert_eq!((cursor(), send(class, "currentCursor")), (Cursor::Text, beam));
        send(class, "hide");
        assert_eq!(cursor(), Cursor::Hidden);
        send(class, "unhide");
        send(class, "pop");
        assert_eq!(cursor(), Cursor::Arrow);

        let win = crate::window::create_window("Cursors", 200, 100);
        let content = send(win as usize, "contentView");
        let rect = CGRect::new(10.0, 10.0, 50.0, 20.0);
        pointer_moved(content as *mut c_void, CGPoint { x: 0.0, y: 0.0 });
        add_rect(content as *mut c_void, std::ptr::null(), rect, beam as *mut c_void);
        pointer_moved(content as *mut c_void, CGPoint { x: 20.0, y: 15.0 });
        assert_eq!(cursor(), Cursor::Text);
        pointer_moved(content as *mut c_void, CGPoint { x: 100.0, y: 15.0 });
        assert_eq!(cursor(), Cursor::Arrow);
    }
}
