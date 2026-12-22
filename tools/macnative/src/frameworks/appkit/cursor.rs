//! NSCursor → wp_cursor_shape_v1 names (Wayland), remembered off-screen.

use super::support::*;
use crate::frameworks::objc;
use std::sync::{Mutex, OnceLock};

#[derive(Default)]
struct CurState {
    shape: &'static str,
    image: u64,
    hot: (f64, f64),
}

static STACK: Mutex<Vec<u64>> = Mutex::new(Vec::new());
static CURRENT: Mutex<u64> = Mutex::new(0);
static HIDDEN: Mutex<bool> = Mutex::new(false);

fn named(slot: &'static OnceLock<u64>, shape: &'static str) -> u64 {
    *slot.get_or_init(|| {
        let obj = unsafe { objc::msg_send(class("NSCursor"), "alloc", &[]) };
        if let Some(s) = st::<CurState>(obj) {
            s.shape = shape;
        }
        obj
    })
}

fn apply(c: u64) {
    *CURRENT.lock().unwrap_or_else(|e| e.into_inner()) = c;
    let shape = st::<CurState>(c).map(|s| s.shape).filter(|s| !s.is_empty()).unwrap_or("default");
    super::backend::set_cursor(shape);
}

pub fn current_shape() -> &'static str {
    let c = *CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    st::<CurState>(c).map(|s| s.shape).filter(|s| !s.is_empty()).unwrap_or("default")
}

macro_rules! cursors {
    ($($f:ident, $sel:literal => $shape:literal),* $(,)?) => {
        $(unsafe extern "C" fn $f(_: u64, _: u64) -> u64 {
            static S: OnceLock<u64> = OnceLock::new();
            named(&S, $shape)
        })*
        const CURSORS: &[(&str, unsafe extern "C" fn(u64, u64) -> u64)] = &[$(($sel, $f)),*];
    };
}
cursors! {
    c_arrow, "arrowCursor" => "default",
    c_ibeam, "IBeamCursor" => "text",
    c_ibeam_v, "IBeamCursorForVerticalLayout" => "vertical-text",
    c_hand, "pointingHandCursor" => "pointer",
    c_cross, "crosshairCursor" => "crosshair",
    c_ew, "resizeLeftRightCursor" => "ew-resize",
    c_w, "resizeLeftCursor" => "w-resize",
    c_e, "resizeRightCursor" => "e-resize",
    c_ns, "resizeUpDownCursor" => "ns-resize",
    c_n, "resizeUpCursor" => "n-resize",
    c_s, "resizeDownCursor" => "s-resize",
    c_closed, "closedHandCursor" => "grabbing",
    c_open, "openHandCursor" => "grab",
    c_no, "operationNotAllowedCursor" => "not-allowed",
    c_copy, "dragCopyCursor" => "copy",
    c_link, "dragLinkCursor" => "alias",
    c_ctx, "contextualMenuCursor" => "context-menu",
    c_poof, "disappearingItemCursor" => "default",
    c_zoom_in, "zoomInCursor" => "zoom-in",
    c_zoom_out, "zoomOutCursor" => "zoom-out",
    c_col, "columnResizeCursor" => "col-resize",
    c_row, "rowResizeCursor" => "row-resize",
    c_nwse, "_windowResizeNorthWestSouthEastCursor" => "nwse-resize",
    c_nesw, "_windowResizeNorthEastSouthWestCursor" => "nesw-resize",
    c_nw, "_windowResizeNorthWestCursor" => "nw-resize",
    c_ne, "_windowResizeNorthEastCursor" => "ne-resize",
    c_sw, "_windowResizeSouthWestCursor" => "sw-resize",
    c_se, "_windowResizeSouthEastCursor" => "se-resize",
}

pub fn register() {
    let c = root("NSCursor")
        .meta("currentCursor", c_current as *const (), "@@:")
        .meta("currentSystemCursor", c_current as *const (), "@@:")
        .meta("hide", c_hide as *const (), "v@:")
        .meta("unhide", c_unhide as *const (), "v@:")
        .meta("setHiddenUntilMouseMoves:", nop1 as *const (), "v@:B")
        .meta("pop", c_pop_class as *const (), "v@:")
        .meta("frameResizeCursorFromPosition:inDirections:", c_frame_resize as *const (), "@@:QQ")
        .meta("columnResizeCursorInDirections:", c_col_dirs as *const (), "@@:Q")
        .meta("rowResizeCursorInDirections:", c_row_dirs as *const (), "@@:Q")
        .inst("initWithImage:hotSpot:", c_init_image as *const (), "@@:@{CGPoint=dd}")
        .inst("initWithImage:foregroundColorHint:backgroundColorHint:hotSpot:", c_init_image4 as *const (), "@@:@@@{CGPoint=dd}")
        .inst("set", c_set as *const (), "v@:")
        .inst("push", c_push as *const (), "v@:")
        .inst("pop", c_pop as *const (), "v@:")
        .inst("image", c_image as *const (), "@@:")
        .inst("hotSpot", c_hot as *const (), "{CGPoint=dd}@:")
        .inst("setOnMouseEntered:", nop1 as *const (), "v@:B")
        .inst("setOnMouseExited:", nop1 as *const (), "v@:B")
        .inst("mouseEntered:", nop1 as *const (), "v@:@")
        .inst("mouseExited:", nop1 as *const (), "v@:@");
    for (sel, f) in CURSORS {
        objc::add_method(c.cls, sel, *f as u64, "@@:", true);
    }
}

unsafe extern "C" fn c_current(_: u64, _: u64) -> u64 {
    let c = *CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    if c != 0 { c } else { unsafe { c_arrow(0, 0) } }
}
unsafe extern "C" fn c_hide(_: u64, _: u64) {
    *HIDDEN.lock().unwrap_or_else(|e| e.into_inner()) = true;
    super::backend::set_cursor("none");
}
unsafe extern "C" fn c_unhide(_: u64, _: u64) {
    *HIDDEN.lock().unwrap_or_else(|e| e.into_inner()) = false;
    super::backend::set_cursor(current_shape());
}
unsafe extern "C" fn c_init_image(this: u64, _: u64, img: u64, hot: NSPoint) -> u64 {
    retain_obj(img);
    if let Some(s) = st::<CurState>(this) {
        s.shape = "default";
        s.image = img;
        s.hot = (hot.x, hot.y);
    }
    this
}
unsafe extern "C" fn c_init_image4(this: u64, s: u64, img: u64, _fg: u64, _bg: u64, hot: NSPoint) -> u64 { unsafe { c_init_image(this, s, img, hot) } }
unsafe extern "C" fn c_set(this: u64, _: u64) { apply(this) }
unsafe extern "C" fn c_push(this: u64, _: u64) {
    let cur = *CURRENT.lock().unwrap_or_else(|e| e.into_inner());
    STACK.lock().unwrap_or_else(|e| e.into_inner()).push(cur);
    apply(this);
}
unsafe extern "C" fn c_pop(_: u64, _: u64) {
    let prev = STACK.lock().unwrap_or_else(|e| e.into_inner()).pop();
    if let Some(p) = prev {
        apply(if p != 0 { p } else { unsafe { c_arrow(0, 0) } });
    }
}
unsafe extern "C" fn c_pop_class(c: u64, s: u64) { unsafe { c_pop(c, s) } }
unsafe extern "C" fn c_image(this: u64, _: u64) -> u64 { st::<CurState>(this).map(|s| s.image).unwrap_or(0) }
unsafe extern "C" fn c_hot(this: u64, _: u64) -> NSPoint { st::<CurState>(this).map(|s| point(s.hot.0, s.hot.1)).unwrap_or(point(0.0, 0.0)) }

// macOS 15 Sequoia NSCursorFrameResizePosition:
// 1=Top, 2=Left, 3=Bottom, 4=Right, 5=TopLeft, 6=TopRight, 7=BottomLeft, 8=BottomRight
// NSCursorFrameResizeDirections: 1=Inward, 2=Outward, 3=All
unsafe extern "C" fn c_frame_resize(_: u64, _: u64, pos: u64, dirs: u64) -> u64 {
    let inward_only = dirs == 1;
    let outward_only = dirs == 2;
    unsafe {
        match pos {
            1 => if inward_only { c_s(0, 0) } else if outward_only { c_n(0, 0) } else { c_ns(0, 0) },
            2 => if inward_only { c_e(0, 0) } else if outward_only { c_w(0, 0) } else { c_ew(0, 0) },
            3 => if inward_only { c_n(0, 0) } else if outward_only { c_s(0, 0) } else { c_ns(0, 0) },
            4 => if inward_only { c_w(0, 0) } else if outward_only { c_e(0, 0) } else { c_ew(0, 0) },
            5 => if outward_only { c_nw(0, 0) } else if inward_only { c_se(0, 0) } else { c_nwse(0, 0) },
            6 => if outward_only { c_ne(0, 0) } else if inward_only { c_sw(0, 0) } else { c_nesw(0, 0) },
            7 => if outward_only { c_sw(0, 0) } else if inward_only { c_ne(0, 0) } else { c_nesw(0, 0) },
            8 => if outward_only { c_se(0, 0) } else if inward_only { c_nw(0, 0) } else { c_nwse(0, 0) },
            _ => c_arrow(0, 0),
        }
    }
}
unsafe extern "C" fn c_col_dirs(_: u64, _: u64, dirs: u64) -> u64 {
    unsafe {
        match dirs {
            1 => c_w(0, 0),
            2 => c_e(0, 0),
            _ => c_col(0, 0),
        }
    }
}
unsafe extern "C" fn c_row_dirs(_: u64, _: u64, dirs: u64) -> u64 {
    unsafe {
        match dirs {
            1 => c_n(0, 0),
            2 => c_s(0, 0),
            _ => c_row(0, 0),
        }
    }
}
