//! NSResponder, NSView, NSTrackingArea.
//!
//! Geometry follows AppKit: a view's frame is in its superview's coordinates,
//! bounds in its own; `isFlipped` (overridable) decides the y direction. Window
//! coordinates are the frame view's (non-flipped, origin bottom left).

use super::event::{self, Ev};
use super::graphics;
use super::support::*;
use crate::frameworks::corefoundation::cf;
use crate::frameworks::coregraphics::cg::context as cg;
use crate::frameworks::coregraphics::cg::geom::CGAffineTransform;
use crate::frameworks::objc;

#[derive(Clone)]
pub struct ViewState {
    pub frame: NSRect,
    pub bounds: NSRect,
    pub subviews: Vec<u64>,
    pub superview: u64,
    pub window: u64,
    pub hidden: bool,
    pub alpha: f64,
    pub needs_display: bool,
    pub needs_layout: bool,
    pub wants_layer: bool,
    pub layer: u64,
    pub tracking: Vec<u64>,
    pub autoresizing: u64,
    pub autoresizes: bool,
    pub tag: i64,
    pub tooltip: u64,
    pub identifier: u64,
    pub menu: u64,
    pub appearance: u64,
    pub next_key: u64,
    pub post_frame: bool,
    pub accepts_touch: bool,
    pub translates: bool,
    pub focus_ring: i64,
    pub redraw_policy: i64,
    pub can_draw_concurrently: bool,
    pub cursor_rects: Vec<(NSRect, u64)>,
    pub gestures: Vec<u64>,
    pub constraints: Vec<u64>,
    pub ref_constraints: Vec<u64>,
    pub layout_guides: Vec<u64>,
    pub safe_area_guide: u64,
    pub margins_guide: u64,
    pub hugging: [f32; 2],
    pub comp_res: [f32; 2],
    pub frame_rotation: f64,
    pub ignores_mouse: bool,
    pub clips_to_bounds: bool,
    pub post_bounds: bool,
    pub wants_edr: bool,
    pub allowed_touch_types: u64,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            frame: zero_rect(),
            bounds: zero_rect(),
            subviews: Vec::new(),
            superview: 0,
            window: 0,
            hidden: false,
            alpha: 1.0,
            needs_display: true,
            needs_layout: true,
            wants_layer: false,
            layer: 0,
            tracking: Vec::new(),
            autoresizing: 0,
            autoresizes: true,
            tag: -1,
            tooltip: 0,
            identifier: 0,
            menu: 0,
            appearance: 0,
            next_key: 0,
            post_frame: true,
            accepts_touch: false,
            translates: true,
            focus_ring: 0,
            redraw_policy: 0,
            can_draw_concurrently: false,
            cursor_rects: Vec::new(),
            gestures: Vec::new(),
            constraints: Vec::new(),
            ref_constraints: Vec::new(),
            layout_guides: Vec::new(),
            safe_area_guide: 0,
            margins_guide: 0,
            hugging: [250.0, 250.0],
            comp_res: [750.0, 750.0],
            frame_rotation: 0.0,
            ignores_mouse: false,
            clips_to_bounds: false,
            post_bounds: false,
            wants_edr: false,
            allowed_touch_types: 0,
        }
    }
}


pub fn vs(obj: u64) -> Option<&'static mut ViewState> {
    st_of::<ViewState>(obj, "NSView")
}
pub fn is_view(obj: u64) -> bool {
    st_get::<ViewState>(obj).is_some() || is_kind(obj, "NSView")
}
pub fn get(obj: u64) -> Option<ViewState> {
    vs(obj).map(|v| v.clone())
}

pub fn flipped(view: u64) -> bool {
    view != 0 && unsafe { objc::msg_send(view, "isFlipped", &[]) } != 0
}

pub fn window_of(view: u64) -> u64 {
    vs(view).map(|v| v.window).unwrap_or(0)
}

pub fn subviews(view: u64) -> Vec<u64> {
    vs(view).map(|v| v.subviews.clone()).unwrap_or_default()
}
pub fn superview(view: u64) -> u64 {
    vs(view).map(|v| v.superview).unwrap_or(0)
}
pub fn frame(view: u64) -> NSRect {
    vs(view).map(|v| v.frame).unwrap_or_else(zero_rect)
}
pub fn bounds(view: u64) -> NSRect {
    vs(view).map(|v| v.bounds).unwrap_or_else(zero_rect)
}

// ---------------------------------------------------------------------------
// Affine helpers

#[derive(Clone, Copy, Debug)]
pub struct Aff {
    pub a: f64,
    pub d: f64,
    pub tx: f64,
    pub ty: f64,
}

impl Aff {
    pub const ID: Aff = Aff { a: 1.0, d: 1.0, tx: 0.0, ty: 0.0 };
    /// self ∘ other (apply other first).
    pub fn then_outer(self, outer: Aff) -> Aff {
        Aff { a: outer.a * self.a, d: outer.d * self.d, tx: outer.a * self.tx + outer.tx, ty: outer.d * self.ty + outer.ty }
    }
    pub fn apply(&self, p: NSPoint) -> NSPoint {
        point(self.a * p.x + self.tx, self.d * p.y + self.ty)
    }
    pub fn inverse(&self) -> Aff {
        let a = if self.a == 0.0 { 1.0 } else { 1.0 / self.a };
        let d = if self.d == 0.0 { 1.0 } else { 1.0 / self.d };
        Aff { a, d, tx: -self.tx * a, ty: -self.ty * d }
    }
    pub fn apply_rect(&self, r: NSRect) -> NSRect {
        let p0 = self.apply(r.origin);
        let p1 = self.apply(point(r.origin.x + r.size.width, r.origin.y + r.size.height));
        rect(p0.x.min(p1.x), p0.y.min(p1.y), (p1.x - p0.x).abs(), (p1.y - p0.y).abs())
    }
    pub fn cg(&self) -> CGAffineTransform {
        CGAffineTransform { a: self.a, b: 0.0, c: 0.0, d: self.d, tx: self.tx, ty: self.ty }
    }
}

/// Maps the view's local coordinates to its superview's.
pub fn to_super(view: u64) -> Aff {
    let Some(v) = get(view) else { return Aff::ID };
    let f = v.frame;
    let b = v.bounds;
    let sx = if b.size.width != 0.0 { f.size.width / b.size.width } else { 1.0 };
    let sy = if b.size.height != 0.0 { f.size.height / b.size.height } else { 1.0 };
    let fv = flipped(view);
    let fs = if v.superview != 0 { flipped(v.superview) } else { false };
    let tx = f.origin.x - b.origin.x * sx;
    let (d, ty) = match (fv, fs) {
        (false, false) => (sy, f.origin.y - b.origin.y * sy),
        (true, false) => (-sy, f.origin.y + (b.origin.y + b.size.height) * sy),
        (false, true) => (-sy, f.origin.y + f.size.height + b.origin.y * sy),
        (true, true) => (sy, f.origin.y + f.size.height - (b.origin.y + b.size.height) * sy),
    };
    Aff { a: sx, d, tx, ty }
}

/// Maps the view's local coordinates to window coordinates (the root view's superview space).
pub fn to_window(view: u64) -> Aff {
    let mut t = Aff::ID;
    let mut v = view;
    for _ in 0..256 {
        if v == 0 {
            break;
        }
        t = t.then_outer(to_super(v));
        v = superview(v);
    }
    t
}

pub fn convert_point(p: NSPoint, from: u64, to: u64) -> NSPoint {
    let w = if from == 0 { p } else { to_window(from).apply(p) };
    if to == 0 { w } else { to_window(to).inverse().apply(w) }
}
pub fn convert_rect(r: NSRect, from: u64, to: u64) -> NSRect {
    let w = if from == 0 { r } else { to_window(from).apply_rect(r) };
    if to == 0 { w } else { to_window(to).inverse().apply_rect(w) }
}

/// View's bounds in window coordinates.
pub fn window_rect(view: u64) -> NSRect {
    to_window(view).apply_rect(bounds(view))
}

/// Visible part of the view in its own coordinates.
pub fn visible_rect(view: u64) -> NSRect {
    let mut r = window_rect(view);
    let mut s = superview(view);
    for _ in 0..256 {
        if s == 0 {
            break;
        }
        r = intersect(r, window_rect(s));
        s = superview(s);
    }
    to_window(view).inverse().apply_rect(r)
}

pub fn intersect(a: NSRect, b: NSRect) -> NSRect {
    let x0 = a.origin.x.max(b.origin.x);
    let y0 = a.origin.y.max(b.origin.y);
    let x1 = (a.origin.x + a.size.width).min(b.origin.x + b.size.width);
    let y1 = (a.origin.y + a.size.height).min(b.origin.y + b.size.height);
    if x1 <= x0 || y1 <= y0 { zero_rect() } else { rect(x0, y0, x1 - x0, y1 - y0) }
}
pub fn union(a: NSRect, b: NSRect) -> NSRect {
    if a.size.width <= 0.0 || a.size.height <= 0.0 {
        return b;
    }
    if b.size.width <= 0.0 || b.size.height <= 0.0 {
        return a;
    }
    let x0 = a.origin.x.min(b.origin.x);
    let y0 = a.origin.y.min(b.origin.y);
    let x1 = (a.origin.x + a.size.width).max(b.origin.x + b.size.width);
    let y1 = (a.origin.y + a.size.height).max(b.origin.y + b.size.height);
    rect(x0, y0, x1 - x0, y1 - y0)
}

// ---------------------------------------------------------------------------
// Hierarchy

pub fn set_window(view: u64, window: u64) {
    let old = match vs(view) {
        Some(v) => v.window,
        None => return,
    };
    // Apps take views apart in these callbacks (Teams does, when its window closes), so this
    // view and its subviews are held until all of them have been told.
    retain_obj(view);
    let subs = subviews(view);
    for s in &subs {
        retain_obj(*s);
    }
    if old != window {
        tell(view, "viewWillMoveToWindow:", &[window]);
        if let Some(v) = vs(view) {
            v.window = window;
        }
    }
    for s in &subs {
        if superview(*s) == view {
            set_window(*s, window);
        }
        release_obj(*s);
    }
    if old != window {
        if let Some(v) = vs(view) {
            if v.layer != 0 || v.wants_layer {
                ensure_layer(view);
            }
        }
        tell(view, "viewDidMoveToWindow", &[]);
        if window != 0 {
            tell(view, "updateTrackingAreas", &[]);
        }
    }
    release_obj(view);
}

pub fn add_subview(parent: u64, sub: u64, index: Option<usize>) {
    if sub == 0 || sub == parent || vs(parent).is_none() {
        return;
    }
    retain_obj(sub);
    let old_parent = superview(sub);
    if old_parent != 0 {
        remove_from_superview(sub, false);
    }
    tell(sub, "viewWillMoveToSuperview:", &[parent]);
    if let Some(p) = vs(parent) {
        let i = index.unwrap_or(p.subviews.len()).min(p.subviews.len());
        p.subviews.insert(i, sub);
        p.needs_display = true;
        p.needs_layout = true;
    }
    if let Some(s) = vs(sub) {
        s.superview = parent;
        s.needs_display = true;
        s.needs_layout = true;
    }
    let win = window_of(parent);
    set_window(sub, win);
    tell(sub, "viewDidMoveToSuperview", &[]);
    tell(parent, "didAddSubview:", &[sub]);
    if let Some(l) = vs(parent).map(|p| p.layer).filter(|l| *l != 0) {
        let sl = vs(sub).map(|s| s.layer).unwrap_or(0);
        if sl != 0 {
            unsafe { objc::msg_send(l, "addSublayer:", &[sl]) };
        }
    }
    super::window::invalidate_view(sub);
}

pub fn remove_from_superview(sub: u64, release: bool) {
    let parent = superview(sub);
    if parent == 0 {
        return;
    }
    retain_obj(sub); // the callbacks below may drop the last other reference
    super::window::invalidate_view(sub);
    tell(parent, "willRemoveSubview:", &[sub]);
    tell(sub, "viewWillMoveToSuperview:", &[0]);
    if let Some(p) = vs(parent) {
        p.subviews.retain(|s| *s != sub);
    }
    if let Some(s) = vs(sub) {
        s.superview = 0;
    }
    let w = window_of(sub);
    if w != 0 {
        super::window::view_removed(w, sub);
    }
    set_window(sub, 0);
    tell(sub, "viewDidMoveToSuperview", &[]);
    if release {
        release_obj(sub);
    }
    release_obj(sub);
}

/// `[view hitTest:p]` semantics with `p` in the superview's coordinates, through objc
/// so overrides participate.
pub fn hit(view: u64, p_in_super: NSPoint) -> u64 {
    unsafe { send_p(view, "hitTest:", p_in_super) }
}

fn default_hit(view: u64, p: NSPoint) -> u64 {
    let Some(v) = get(view) else { return 0 };
    if v.hidden || v.ignores_mouse {
        return 0;
    }
    let to_sup = to_super(view);
    let local = to_sup.inverse().apply(p);
    let fr = v.frame;
    if !contains(fr, p) {
        return 0;
    }
    for s in v.subviews.iter().rev() {
        let h = hit(*s, local);
        if h != 0 {
            return h;
        }
    }
    view
}

// ---------------------------------------------------------------------------
// Drawing

/// Mark the view dirty and schedule the window's display.
pub fn set_needs_display(view: u64, r: Option<NSRect>) {
    let Some(v) = vs(view) else { return };
    v.needs_display = true;
    let win = v.window;
    if win != 0 {
        let wr = match r {
            Some(r) => to_window(view).apply_rect(r),
            None => window_rect(view),
        };
        super::window::add_dirty(win, wr);
    }
}

/// Draw `view` and its subviews into the current CG context (window coordinates),
/// limited to `dirty` (window coordinates).
pub fn draw_tree(view: u64, ctx: cf::CFTypeRef, dirty: NSRect, parent: Aff) {
    let Some(v) = get(view) else { return };
    if v.hidden || v.alpha <= 0.001 {
        return;
    }
    let t = to_super(view).then_outer(parent);
    let win_rect = t.apply_rect(v.bounds);
    let visible = intersect(win_rect, dirty);
    if visible.size.width <= 0.0 || visible.size.height <= 0.0 {
        return;
    }
    unsafe {
        cg::CGContextSaveGState(ctx);
        cg::CGContextClipToRect(ctx, visible);
        cg::CGContextConcatCTM(ctx, t.cg());
        if v.alpha < 1.0 {
            cg::CGContextSetAlpha(ctx, v.alpha);
        }
    }
    let local_dirty = t.inverse().apply_rect(visible);
    let fl = flipped(view);
    if let Some(s) = vs(view) {
        s.needs_display = false;
    }
    graphics::push(ctx, fl);
    tell(view, "viewWillDraw", &[]);
    let use_update_layer = v.wants_layer && responds(view, "wantsUpdateLayer") && unsafe { objc::msg_send(view, "wantsUpdateLayer", &[]) } != 0;
    if use_update_layer {
        tell(view, "updateLayer", &[]);
    } else {
        unsafe { send_r(view, "drawRect:", local_dirty) };
    }
    graphics::pop();
    unsafe { cg::CGContextRestoreGState(ctx) };
    // Re-read subviews after viewWillDraw/drawRect: (e.g. NSTableView/NSOutlineView/NSCollectionView
    // materialize row/item subviews inside viewWillDraw).
    let subs = subviews(view);
    // Subviews clip to this view's bounds.
    unsafe {
        cg::CGContextSaveGState(ctx);
        cg::CGContextClipToRect(ctx, visible);
    }
    for s in subs {
        draw_tree(s, ctx, visible, t);
    }
    unsafe { cg::CGContextRestoreGState(ctx) };
}

/// Every view under `view` that has a CALayer with content of its own, with its
/// window rect (for compositing the layer tree after the CPU pass).
pub fn layer_views(view: u64, out: &mut Vec<(u64, u64, NSRect)>) {
    let Some(v) = get(view) else { return };
    if v.hidden {
        return;
    }
    if v.layer != 0 {
        out.push((view, v.layer, window_rect(view)));
    }
    for s in v.subviews {
        layer_views(s, out);
    }
}

fn ensure_layer(view: u64) -> u64 {
    let existing = vs(view).map(|v| v.layer).unwrap_or(0);
    if existing != 0 {
        return existing;
    }
    let layer = unsafe { objc::msg_send(view, "makeBackingLayer", &[]) };
    if layer == 0 {
        return 0;
    }
    retain_obj(layer);
    if let Some(v) = vs(view) {
        v.layer = layer;
    }
    sync_layer_geometry(view);
    unsafe { objc::msg_send(layer, "setDelegate:", &[view]) };
    let parent = superview(view);
    let pl = vs(parent).map(|p| p.layer).unwrap_or(0);
    if pl != 0 {
        unsafe { objc::msg_send(pl, "addSublayer:", &[layer]) };
    }
    layer
}

pub fn sync_layer_geometry(view: u64) {
    let Some(v) = get(view) else { return };
    if v.layer == 0 {
        return;
    }
    unsafe {
        send_r(v.layer, "setBounds:", rect(v.bounds.origin.x, v.bounds.origin.y, v.bounds.size.width, v.bounds.size.height));
        send_p(v.layer, "setAnchorPoint:", point(0.0, 0.0));
        send_p(v.layer, "setPosition:", v.frame.origin);
    }
}

// ---------------------------------------------------------------------------
// Event routing helpers (used by NSWindow)

pub fn tracking_areas_in(view: u64, out: &mut Vec<(u64, u64)>) {
    let Some(v) = get(view) else { return };
    if v.hidden {
        return;
    }
    for a in &v.tracking {
        out.push((view, *a));
    }
    for s in v.subviews {
        tracking_areas_in(s, out);
    }
}

#[derive(Clone)]
pub struct TrackState {
    pub rect: NSRect,
    pub options: u64,
    pub owner: u64,
    pub user: u64,
    pub view: u64,
    pub inside: bool,
}

impl Default for TrackState {
    fn default() -> Self {
        Self { rect: zero_rect(), options: 0, owner: 0, user: 0, view: 0, inside: false }
    }
}

pub fn track(area: u64) -> Option<&'static mut TrackState> {
    st::<TrackState>(area)
}

// ---------------------------------------------------------------------------
// Key bindings for interpretKeyEvents: (the standard macOS StandardKeyBinding.dict subset).

fn binding(ev: &Ev) -> Option<&'static str> {
    use super::keys::{COMMAND, CONTROL, OPTION, SHIFT};
    let shift = ev.mods & SHIFT != 0;
    let alt = ev.mods & OPTION != 0;
    let cmd = ev.mods & COMMAND != 0;
    let ctrl = ev.mods & CONTROL != 0;
    Some(match ev.key {
        0x24 | 0x4C => if alt { "insertNewlineIgnoringFieldEditor:" } else { "insertNewline:" },
        0x30 => if shift { "insertBacktab:" } else { "insertTab:" },
        0x33 => if alt { "deleteWordBackward:" } else if cmd { "deleteToBeginningOfLine:" } else { "deleteBackward:" },
        0x75 => if alt { "deleteWordForward:" } else { "deleteForward:" },
        0x35 => "cancelOperation:",
        0x7B => match (shift, alt, cmd) {
            (false, false, false) => "moveLeft:",
            (true, false, false) => "moveLeftAndModifySelection:",
            (false, true, false) => "moveWordLeft:",
            (true, true, false) => "moveWordLeftAndModifySelection:",
            (false, _, true) => "moveToLeftEndOfLine:",
            (true, _, true) => "moveToLeftEndOfLineAndModifySelection:",
        },
        0x7C => match (shift, alt, cmd) {
            (false, false, false) => "moveRight:",
            (true, false, false) => "moveRightAndModifySelection:",
            (false, true, false) => "moveWordRight:",
            (true, true, false) => "moveWordRightAndModifySelection:",
            (false, _, true) => "moveToRightEndOfLine:",
            (true, _, true) => "moveToRightEndOfLineAndModifySelection:",
        },
        0x7E => match (shift, cmd) {
            (false, false) => "moveUp:",
            (true, false) => "moveUpAndModifySelection:",
            (false, true) => "moveToBeginningOfDocument:",
            (true, true) => "moveToBeginningOfDocumentAndModifySelection:",
        },
        0x7D => match (shift, cmd) {
            (false, false) => "moveDown:",
            (true, false) => "moveDownAndModifySelection:",
            (false, true) => "moveToEndOfDocument:",
            (true, true) => "moveToEndOfDocumentAndModifySelection:",
        },
        0x73 => "scrollToBeginningOfDocument:",
        0x77 => "scrollToEndOfDocument:",
        0x74 => "scrollPageUp:",
        0x79 => "scrollPageDown:",
        0x00 if ctrl => "moveToBeginningOfParagraph:",
        0x0E if ctrl => "moveToEndOfParagraph:",
        _ => return None,
    })
}

fn is_text_char(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| !c.is_control() && !('\u{F700}'..='\u{F8FF}').contains(&c))
}

pub fn interpret_key(target: u64, ev: u64) {
    let Some(e) = event::get(ev) else { return };
    if e.ty != event::KEY_DOWN {
        return;
    }
    let cmd_or_ctrl = e.mods & (super::keys::COMMAND | super::keys::CONTROL) != 0;
    if let Some(sel) = binding(&e) {
        let s = objc::selector(sel);
        unsafe { objc::msg_send(target, "doCommandBySelector:", &[s]) };
        return;
    }
    if is_text_char(&e.chars) && !cmd_or_ctrl {
        let t = ns(&e.chars);
        if responds(target, "insertText:replacementRange:") {
            unsafe { objc::msg_send(target, "insertText:replacementRange:", &[t, i64::MAX as u64, 0]) };
        } else {
            unsafe { objc::msg_send(target, "insertText:", &[t]) };
        }
    }
}

static RESP_TOUCH_BAR: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, u64>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
#[derive(Default)]
struct TbState { del: u64, ids: u64, cid: u64, tpl: u64 }
static TB_STATE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, TbState>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
#[derive(Default)]
struct TbiState { id: u64, view: u64 }
static TBI_STATE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, TbiState>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

unsafe extern "C" fn resp_touch_bar(this: u64, _: u64) -> u64 {
    if let Some(&tb) = RESP_TOUCH_BAR.lock().unwrap().get(&this) {
        if tb != 0 { return tb; }
    }
    let made = objc::msg_send(this, "makeTouchBar", &[]);
    if made != 0 {
        objc::retain_object(made);
        RESP_TOUCH_BAR.lock().unwrap().insert(this, made);
    }
    made
}
unsafe extern "C" fn resp_set_touch_bar(this: u64, _: u64, tb: u64) {
    if tb != 0 { objc::retain_object(tb); }
    if let Some(old) = RESP_TOUCH_BAR.lock().unwrap().insert(this, tb) {
        if old != 0 { objc::release_object(old); }
    }
}
unsafe extern "C" fn ret_zero(_t: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn ret_zero1(_t: u64, _: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn ret_zero_f(_t: u64, _: u64) -> f32 { 0.0 }
unsafe extern "C" fn tb_get_del(this: u64, _: u64) -> u64 { TB_STATE.lock().unwrap().get(&this).map(|s| s.del).unwrap_or(0) }
unsafe extern "C" fn tb_set_del(this: u64, _: u64, v: u64) { TB_STATE.lock().unwrap().entry(this).or_default().del = v; }
unsafe extern "C" fn tb_get_ids(this: u64, _: u64) -> u64 { TB_STATE.lock().unwrap().get(&this).map(|s| s.ids).unwrap_or(0) }
unsafe extern "C" fn tb_set_ids(this: u64, _: u64, v: u64) {
    if v != 0 { objc::retain_object(v); }
    let mut g = TB_STATE.lock().unwrap();
    let st = g.entry(this).or_default();
    if st.ids != 0 { objc::release_object(st.ids); }
    st.ids = v;
}
unsafe extern "C" fn tb_get_cid(this: u64, _: u64) -> u64 { TB_STATE.lock().unwrap().get(&this).map(|s| s.cid).unwrap_or(0) }
unsafe extern "C" fn tb_set_cid(this: u64, _: u64, v: u64) {
    if v != 0 { objc::retain_object(v); }
    let mut g = TB_STATE.lock().unwrap();
    let st = g.entry(this).or_default();
    if st.cid != 0 { objc::release_object(st.cid); }
    st.cid = v;
}
unsafe extern "C" fn tb_get_tpl(this: u64, _: u64) -> u64 { TB_STATE.lock().unwrap().get(&this).map(|s| s.tpl).unwrap_or(0) }
unsafe extern "C" fn tb_set_tpl(this: u64, _: u64, v: u64) {
    if v != 0 { objc::retain_object(v); }
    let mut g = TB_STATE.lock().unwrap();
    let st = g.entry(this).or_default();
    if st.tpl != 0 { objc::release_object(st.tpl); }
    st.tpl = v;
}
unsafe extern "C" fn tbi_init(this: u64, _: u64, id: u64) -> u64 {
    if id != 0 { objc::retain_object(id); }
    TBI_STATE.lock().unwrap().entry(this).or_default().id = id;
    this
}
unsafe extern "C" fn tbi_id(this: u64, _: u64) -> u64 { TBI_STATE.lock().unwrap().get(&this).map(|s| s.id).unwrap_or(0) }
unsafe extern "C" fn tbi_view(this: u64, _: u64) -> u64 { TBI_STATE.lock().unwrap().get(&this).map(|s| s.view).unwrap_or(0) }
unsafe extern "C" fn tbi_set_view(this: u64, _: u64, v: u64) {
    if v != 0 { objc::retain_object(v); }
    let mut g = TBI_STATE.lock().unwrap();
    let st = g.entry(this).or_default();
    if st.view != 0 { objc::release_object(st.view); }
    st.view = v;
}
unsafe extern "C" fn tbi_group(cls: u64, _: u64, id: u64, _items: u64) -> u64 {
    let o = objc::msg_send(cls, "alloc", &[]);
    let o = objc::msg_send(o, "initWithIdentifier:", &[id]);
    objc::autorelease_object(o)
}

static DRAGGED_TYPES: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, u64>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

pub(super) unsafe extern "C" fn register_dragged_types(this: u64, _: u64, types: u64) {
    let copied = if types != 0 { objc::msg_send(types, "copy", &[]) } else { 0 };
    if let Some(old) = DRAGGED_TYPES.lock().unwrap().insert(this, copied) {
        if old != 0 { objc::release_object(old); }
    }
}
pub(super) unsafe extern "C" fn unregister_dragged_types(this: u64, _: u64) {
    if let Some(old) = DRAGGED_TYPES.lock().unwrap().remove(&this) {
        if old != 0 { objc::release_object(old); }
    }
}
pub(super) unsafe extern "C" fn registered_dragged_types(this: u64, _: u64) -> u64 {
    if let Some(&arr) = DRAGGED_TYPES.lock().unwrap().get(&this) {
        if arr != 0 { return arr; }
    }
    objc::msg_send(class("NSArray"), "array", &[])
}

static AX_REMOTE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, (i32, u64, u64)>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));

unsafe extern "C" fn ax_remote_token(_cls: u64, _: u64, elem: u64) -> u64 {
    let mut bytes = [0u8; 16];
    let pid = unsafe { libc_getpid() };
    bytes[0..4].copy_from_slice(&pid.to_le_bytes());
    bytes[8..16].copy_from_slice(&elem.to_le_bytes());
    let data = crate::frameworks::corefoundation::cf::bridge::data_new(&bytes, false) as u64;
    objc::autorelease_object(data)
}
extern "C" {
    #[link_name = "getpid"]
    fn libc_getpid() -> i32;
}
unsafe extern "C" fn ax_remote_init(this: u64, _: u64, token: u64) -> u64 {
    let pid = crate::frameworks::corefoundation::cf::bridge::data_bytes(token as _)
        .and_then(|b| (b.len() >= 4).then(|| i32::from_le_bytes([b[0], b[1], b[2], b[3]])))
        .unwrap_or(0);
    AX_REMOTE.lock().unwrap().insert(this, (pid, 0, 0));
    this
}
unsafe extern "C" fn ax_remote_pid(this: u64, _: u64) -> i32 {
    AX_REMOTE.lock().unwrap().get(&this).map(|t| t.0).unwrap_or(0)
}
unsafe extern "C" fn ax_remote_win(this: u64, _: u64) -> u64 {
    AX_REMOTE.lock().unwrap().get(&this).map(|t| t.1).unwrap_or(0)
}
unsafe extern "C" fn ax_remote_set_win(this: u64, _: u64, w: u64) {
    AX_REMOTE.lock().unwrap().entry(this).or_insert((0, 0, 0)).1 = w;
}
unsafe extern "C" fn ax_remote_top(this: u64, _: u64) -> u64 {
    AX_REMOTE.lock().unwrap().get(&this).map(|t| t.2).unwrap_or(0)
}
unsafe extern "C" fn ax_zero_rect(_t: u64, _: u64) -> NSRect { zero_rect() }
unsafe extern "C" fn ax_remote_set_top(this: u64, _: u64, w: u64) {
    AX_REMOTE.lock().unwrap().entry(this).or_insert((0, 0, 0)).2 = w;
}

// ---------------------------------------------------------------------------
// Registration

pub fn register() {
    let _ = root("NSResponder")
        .inst("init", init_self as *const (), "@@:")
        .inst("nextResponder", resp_next as *const (), "@@:")
        .inst("setNextResponder:", resp_set_next as *const (), "v@:@")
        .inst("acceptsFirstResponder", ret_no as *const (), "B@:")
        .inst("becomeFirstResponder", ret_yes as *const (), "B@:")
        .inst("resignFirstResponder", ret_yes as *const (), "B@:")
        .inst("validateProposedFirstResponder:forEvent:", ret_yes2 as *const (), "B@:@@")
        .inst("interpretKeyEvents:", resp_interpret as *const (), "v@:@")
        .inst("insertText:", nop1 as *const (), "v@:@")
        .inst("doCommandBySelector:", resp_do_command as *const (), "v@::")
        .inst("tryToPerform:with:", resp_try as *const (), "B@::@")
        .inst("performKeyEquivalent:", ret_no1 as *const (), "B@:@")
        .inst("noResponderFor:", nop1 as *const (), "v@::")
        .inst("menu", resp_menu as *const (), "@@:")
        .inst("setMenu:", resp_set_menu as *const (), "v@:@")
        .inst("touchBar", resp_touch_bar as *const (), "@@:")
        .inst("setTouchBar:", resp_set_touch_bar as *const (), "v@:@")
        .inst("makeTouchBar", ret_zero as *const (), "@@:")
        .inst("undoManager", resp_undo as *const (), "@@:")
        .inst("initWithCoder:", init_coder_resp as *const (), "@@:@");
    let _ = root("NSTouchBar")
        .inst("init", init_self as *const (), "@@:")
        .inst("delegate", tb_get_del as *const (), "@@:")
        .inst("setDelegate:", tb_set_del as *const (), "v@:@")
        .inst("defaultItemIdentifiers", tb_get_ids as *const (), "@@:")
        .inst("setDefaultItemIdentifiers:", tb_set_ids as *const (), "v@:@")
        .inst("customizationIdentifier", tb_get_cid as *const (), "@@:")
        .inst("setCustomizationIdentifier:", tb_set_cid as *const (), "v@:@")
        .inst("customizationAllowedItemIdentifiers", tb_get_ids as *const (), "@@:")
        .inst("setCustomizationAllowedItemIdentifiers:", nop1 as *const (), "v@:@")
        .inst("customizationRequiredItemIdentifiers", tb_get_ids as *const (), "@@:")
        .inst("setCustomizationRequiredItemIdentifiers:", nop1 as *const (), "v@:@")
        .inst("templateItems", tb_get_tpl as *const (), "@@:")
        .inst("setTemplateItems:", tb_set_tpl as *const (), "v@:@")
        .inst("principalItemIdentifier", ret_zero as *const (), "@@:")
        .inst("setPrincipalItemIdentifier:", nop1 as *const (), "v@:@")
        .inst("escapeKeyReplacementItemIdentifier", ret_zero as *const (), "@@:")
        .inst("setEscapeKeyReplacementItemIdentifier:", nop1 as *const (), "v@:@")
        .inst("itemForIdentifier:", ret_zero1 as *const (), "@@:@")
        .inst("isVisible", ret_no as *const (), "B@:");
    let _ = root("NSTouchBarItem")
        .inst("initWithIdentifier:", tbi_init as *const (), "@@:@")
        .inst("identifier", tbi_id as *const (), "@@:")
        .inst("view", tbi_view as *const (), "@@:")
        .inst("setView:", tbi_set_view as *const (), "v@:@")
        .inst("customizationLabel", ret_zero as *const (), "@@:")
        .inst("setCustomizationLabel:", nop1 as *const (), "v@:@")
        .inst("visibilityPriority", ret_zero_f as *const (), "f@:")
        .inst("setVisibilityPriority:", nop1 as *const (), "v@:f")
        .inst("isVisible", ret_no as *const (), "B@:");
    let _ = sub("NSCustomTouchBarItem", "NSTouchBarItem")
        .inst("viewController", ret_zero as *const (), "@@:")
        .inst("setViewController:", nop1 as *const (), "v@:@");
    let _ = sub("NSSliderTouchBarItem", "NSTouchBarItem")
        .inst("slider", tbi_view as *const (), "@@:")
        .inst("setSlider:", tbi_set_view as *const (), "v@:@")
        .inst("label", ret_zero as *const (), "@@:")
        .inst("setLabel:", nop1 as *const (), "v@:@")
        .inst("target", ret_zero as *const (), "@@:")
        .inst("setTarget:", nop1 as *const (), "v@:@")
        .inst("action", ret_zero as *const (), ":@:")
        .inst("setAction:", nop1 as *const (), "v@::");
    let _ = sub("NSGroupTouchBarItem", "NSTouchBarItem")
        .meta("groupItemWithIdentifier:items:", tbi_group as *const (), "@@:@@")
        .inst("groupTouchBar", ret_zero as *const (), "@@:")
        .inst("setGroupTouchBar:", nop1 as *const (), "v@:@");
    let _ = sub("NSPopoverTouchBarItem", "NSTouchBarItem")
        .inst("popoverTouchBar", ret_zero as *const (), "@@:")
        .inst("setPopoverTouchBar:", nop1 as *const (), "v@:@")
        .inst("collapsedRepresentation", ret_zero as *const (), "@@:")
        .inst("setCollapsedRepresentation:", nop1 as *const (), "v@:@")
        .inst("collapsedRepresentationLabel", ret_zero as *const (), "@@:")
        .inst("setCollapsedRepresentationLabel:", nop1 as *const (), "v@:@")
        .inst("collapsedRepresentationImage", ret_zero as *const (), "@@:")
        .inst("setCollapsedRepresentationImage:", nop1 as *const (), "v@:@");
    let resp = class("NSResponder");
    for sel in [
        "mouseDown:", "mouseUp:", "mouseDragged:", "mouseMoved:", "mouseEntered:", "mouseExited:",
        "rightMouseDown:", "rightMouseUp:", "rightMouseDragged:", "otherMouseDown:", "otherMouseUp:",
        "otherMouseDragged:", "scrollWheel:", "keyDown:", "keyUp:", "flagsChanged:", "cursorUpdate:",
        "magnifyWithEvent:", "rotateWithEvent:", "swipeWithEvent:", "beginGestureWithEvent:",
        "endGestureWithEvent:", "smartMagnifyWithEvent:", "pressureChangeWithEvent:", "tabletPoint:",
        "tabletProximity:", "touchesBeganWithEvent:", "touchesMovedWithEvent:", "touchesEndedWithEvent:",
        "touchesCancelledWithEvent:", "quickLookWithEvent:", "changeModeWithEvent:",
    ] {
        objc::add_method(resp, sel, resp_forward as u64, "v@:@", false);
    }

    let _ = root("NSAccessibilityElement")
        .inst("init", init_self as *const (), "@@:")
        .inst("accessibilityParent", ret_zero as *const (), "@@:")
        .inst("setAccessibilityParent:", nop1 as *const (), "v@:@")
        .inst("accessibilityFrame", ax_zero_rect as *const (), "{CGRect=dddd}@:")
        .inst("setAccessibilityFrame:", nop1 as *const (), "v@:{CGRect=dddd}");
    let _ = root("NSAccessibilityRemoteUIElement")
        .meta("registerRemoteUIProcessIdentifier:", nop1 as *const (), "v@:i")
        .meta("remoteTokenForLocalUIElement:", ax_remote_token as *const (), "@@:@")
        .meta("isRemoteUIApp", ret_no as *const (), "B@:")
        .meta("setRemoteUIApp:", nop1 as *const (), "v@:B")
        .inst("initWithRemoteToken:", ax_remote_init as *const (), "@@:@")
        .inst("processIdentifier", ax_remote_pid as *const (), "i@:")
        .inst("windowUIElement", ax_remote_win as *const (), "@@:")
        .inst("setWindowUIElement:", ax_remote_set_win as *const (), "v@:@")
        .inst("topLevelUIElement", ax_remote_top as *const (), "@@:")
        .inst("setTopLevelUIElement:", ax_remote_set_top as *const (), "v@:@");

    let _ = sub("NSView", "NSResponder")
        .inst("initWithFrame:", init_frame as *const (), "@@:{CGRect=dddd}")
        .inst("init", init_zero as *const (), "@@:")
        .inst("initWithCoder:", init_coder_view as *const (), "@@:@")
        .inst("frame", v_frame as *const (), "{CGRect=dddd}@:")
        .inst("setFrame:", v_set_frame as *const (), "v@:{CGRect=dddd}")
        .inst("setFrameOrigin:", v_set_origin as *const (), "v@:{CGPoint=dd}")
        .inst("setFrameSize:", v_set_size as *const (), "v@:{CGSize=dd}")
        .inst("setFrameRotation:", v_set_rotation as *const (), "v@:d")
        .inst("frameRotation", v_rotation as *const (), "d@:")
        .inst("setFrameCenterRotation:", v_set_rotation as *const (), "v@:d")
        .inst("bounds", v_bounds as *const (), "{CGRect=dddd}@:")
        .inst("setBounds:", v_set_bounds as *const (), "v@:{CGRect=dddd}")
        .inst("setBoundsOrigin:", v_bounds_origin as *const (), "v@:{CGPoint=dd}")
        .inst("setBoundsSize:", v_bounds_size as *const (), "v@:{CGSize=dd}")
        .inst("translateOriginToPoint:", v_translate as *const (), "v@:{CGPoint=dd}")
        .inst("superview", v_super as *const (), "@@:")
        .inst("subviews", v_subs as *const (), "@@:")
        .inst("setSubviews:", v_set_subs as *const (), "v@:@")
        .inst("window", v_window as *const (), "@@:")
        .inst("addSubview:", v_add as *const (), "v@:@")
        .inst("addSubview:positioned:relativeTo:", v_add_pos as *const (), "v@:@q@")
        .inst("replaceSubview:with:", v_replace as *const (), "v@:@@")
        .inst("sortSubviewsUsingFunction:context:", v_sort as *const (), "v@:^?^v")
        .inst("removeFromSuperview", v_remove as *const (), "v@:")
        .inst("removeFromSuperviewWithoutNeedingDisplay", v_remove as *const (), "v@:")
        .inst("isDescendantOf:", v_desc as *const (), "B@:@")
        .inst("ancestorSharedWithView:", v_ancestor as *const (), "@@:@")
        .inst("opaqueAncestor", v_opaque_ancestor as *const (), "@@:")
        .inst("viewDidMoveToSuperview", nop as *const (), "v@:")
        .inst("viewDidMoveToWindow", nop as *const (), "v@:")
        .inst("viewWillMoveToSuperview:", nop1 as *const (), "v@:@")
        .inst("viewWillMoveToWindow:", nop1 as *const (), "v@:@")
        .inst("didAddSubview:", nop1 as *const (), "v@:@")
        .inst("willRemoveSubview:", nop1 as *const (), "v@:@")
        .inst("viewDidHide", nop as *const (), "v@:")
        .inst("viewDidUnhide", nop as *const (), "v@:")
        .inst("viewWillDraw", nop as *const (), "v@:")
        .inst("viewDidChangeBackingProperties", nop as *const (), "v@:")
        .inst("viewDidChangeEffectiveAppearance", nop as *const (), "v@:")
        .inst("setNeedsDisplay:", v_needs as *const (), "v@:B")
        .inst("setNeedsDisplayInRect:", v_needs_rect as *const (), "v@:{CGRect=dddd}")
        .inst("needsDisplay", v_needs_get as *const (), "B@:")
        .inst("display", v_display as *const (), "v@:")
        .inst("displayIfNeeded", v_display as *const (), "v@:")
        .inst("displayIfNeededIgnoringOpacity", v_display as *const (), "v@:")
        .inst("displayRect:", v_display_rect as *const (), "v@:{CGRect=dddd}")
        .inst("displayIfNeededInRect:", v_display_rect as *const (), "v@:{CGRect=dddd}")
        .inst("displayRectIgnoringOpacity:", v_display_rect as *const (), "v@:{CGRect=dddd}")
        .inst("displayRectIgnoringOpacity:inContext:", v_display_in_ctx as *const (), "v@:{CGRect=dddd}@")
        .inst("drawRect:", v_draw as *const (), "v@:{CGRect=dddd}")
        .inst("lockFocus", v_lock_focus as *const (), "v@:")
        .inst("lockFocusIfCanDraw", v_lock_focus_b as *const (), "B@:")
        .inst("registerForDraggedTypes:", register_dragged_types as *const (), "v@:@")
        .inst("unregisterDraggedTypes", unregister_dragged_types as *const (), "v@:")
        .inst("registeredDraggedTypes", registered_dragged_types as *const (), "@@:")
        .inst("setWantsBestResolutionOpenGLSurface:", nop1 as *const (), "v@:B")
        .inst("wantsBestResolutionOpenGLSurface", ret_yes as *const (), "B@:")
        .inst("setWantsExtendedDynamicRangeOpenGLSurface:", v_set_edr as *const (), "v@:B")
        .inst("wantsExtendedDynamicRangeOpenGLSurface", v_edr as *const (), "B@:")
        .inst("setClipsToBounds:", v_set_clips as *const (), "v@:B")
        .inst("clipsToBounds", v_clips as *const (), "B@:")
        .inst("setPostsBoundsChangedNotifications:", v_set_post_bounds as *const (), "v@:B")
        .inst("postsBoundsChangedNotifications", v_post_bounds as *const (), "B@:")
        .inst("setAcceptsTouchEvents:", v_set_accepts_touch as *const (), "v@:B")
        .inst("acceptsTouchEvents", v_accepts_touch as *const (), "B@:")
        .inst("setAllowedTouchTypes:", v_set_touch_types as *const (), "v@:Q")
        .inst("allowedTouchTypes", v_touch_types as *const (), "Q@:")
        .inst("animator", ret_self as *const (), "@@:")
        .inst("inputContext", ret_zero as *const (), "@@:")
        .inst("unlockFocus", v_unlock_focus as *const (), "v@:")
        .inst("canDraw", ret_yes as *const (), "B@:")
        .inst("canDrawConcurrently", v_can_draw_conc as *const (), "B@:")
        .inst("setCanDrawConcurrently:", v_set_can_draw_conc as *const (), "v@:B")
        .inst("wantsDefaultClipping", ret_yes as *const (), "B@:")
        .inst("hitTest:", v_hit as *const (), "@@:{CGPoint=dd}")
        .inst("mouse:inRect:", v_mouse_in as *const (), "B@:{CGPoint=dd}{CGRect=dddd}")
        .inst("acceptsFirstMouse:", ret_no1 as *const (), "B@:@")
        .inst("isHidden", v_hidden as *const (), "B@:")
        .inst("setHidden:", v_set_hidden as *const (), "v@:B")
        .inst("isHiddenOrHasHiddenAncestor", v_hidden_anc as *const (), "B@:")
        .inst("setAlphaValue:", v_alpha as *const (), "v@:d")
        .inst("alphaValue", v_alpha_get as *const (), "d@:")
        .inst("isOpaque", ret_no as *const (), "B@:")
        .inst("isFlipped", ret_no as *const (), "B@:")
        .inst("isRotatedFromBase", ret_no as *const (), "B@:")
        .inst("isRotatedOrScaledFromBase", ret_no as *const (), "B@:")
        .inst("setWantsLayer:", v_wants as *const (), "v@:B")
        .inst("wantsLayer", v_wants_get as *const (), "B@:")
        .inst("displayLinkWithTarget:selector:", v_display_link as *const (), "@@:@:")
        .inst("wantsUpdateLayer", ret_no as *const (), "B@:")
        .inst("updateLayer", nop as *const (), "v@:")
        .inst("layer", v_layer as *const (), "@@:")
        .inst("setLayer:", v_set_layer as *const (), "v@:@")
        .inst("makeBackingLayer", v_make_layer as *const (), "@@:")
        .inst("setLayerContentsRedrawPolicy:", v_set_policy as *const (), "v@:q")
        .inst("layerContentsRedrawPolicy", v_policy as *const (), "q@:")
        .inst("setNeedsLayout:", v_needs_layout as *const (), "v@:B")
        .inst("needsLayout", v_needs_layout_get as *const (), "B@:")
        .inst("layout", v_layout as *const (), "v@:")
        .inst("layoutSubtreeIfNeeded", v_layout_tree as *const (), "v@:")
        .inst("addTrackingArea:", v_add_track as *const (), "v@:@")
        .inst("removeTrackingArea:", v_rm_track as *const (), "v@:@")
        .inst("trackingAreas", v_tracks as *const (), "@@:")
        .inst("updateTrackingAreas", nop as *const (), "v@:")
        .inst("addTrackingRect:owner:userData:assumeInside:", v_add_track_rect as *const (), "q@:{CGRect=dddd}@^vB")
        .inst("addCursorRect:cursor:", v_cursor as *const (), "v@:{CGRect=dddd}@")
        .inst("discardCursorRects", v_discard_cursors as *const (), "v@:")
        .inst("resetCursorRects", nop as *const (), "v@:")
        .inst("setAutoresizingMask:", v_mask as *const (), "v@:Q")
        .inst("autoresizingMask", v_mask_get as *const (), "Q@:")
        .inst("setAutoresizesSubviews:", v_auto as *const (), "v@:B")
        .inst("autoresizesSubviews", v_auto_get as *const (), "B@:")
        .inst("resizeSubviewsWithOldSize:", v_resize_subs as *const (), "v@:{CGSize=dd}")
        .inst("resizeWithOldSuperviewSize:", v_resize_with as *const (), "v@:{CGSize=dd}")
        .inst("setPostsFrameChangedNotifications:", v_set_posts as *const (), "v@:B")
        .inst("postsFrameChangedNotifications", v_posts as *const (), "B@:")
        .inst("tag", v_tag as *const (), "q@:")
        .inst("setTag:", v_set_tag as *const (), "v@:q")
        .inst("viewWithTag:", v_with_tag as *const (), "@@:q")
        .inst("setToolTip:", v_tip as *const (), "v@:@")
        .inst("toolTip", v_tip_get as *const (), "@@:")
        .inst("removeAllToolTips", v_remove_all_tips as *const (), "v@:")
        .inst("addToolTipRect:owner:userData:", v_add_tip_rect as *const (), "q@:{CGRect=dddd}@^v")
        .inst("removeToolTip:", v_remove_tip as *const (), "v@:q")
        .inst("identifier", v_ident as *const (), "@@:")
        .inst("setIdentifier:", v_set_ident as *const (), "v@:@")
        .inst("convertPoint:fromView:", v_conv_from as *const (), "{CGPoint=dd}@:{CGPoint=dd}@")
        .inst("convertPoint:toView:", v_conv_to as *const (), "{CGPoint=dd}@:{CGPoint=dd}@")
        .inst("convertSize:fromView:", v_conv_size as *const (), "{CGSize=dd}@:{CGSize=dd}@")
        .inst("convertSize:toView:", v_conv_size as *const (), "{CGSize=dd}@:{CGSize=dd}@")
        .inst("convertRect:fromView:", v_conv_rect_from as *const (), "{CGRect=dddd}@:{CGRect=dddd}@")
        .inst("convertRect:toView:", v_conv_rect_to as *const (), "{CGRect=dddd}@:{CGRect=dddd}@")
        .inst("convertPointToBacking:", v_pt_to_backing as *const (), "{CGPoint=dd}@:{CGPoint=dd}")
        .inst("convertPointFromBacking:", v_pt_from_backing as *const (), "{CGPoint=dd}@:{CGPoint=dd}")
        .inst("convertSizeToBacking:", v_size_to_backing as *const (), "{CGSize=dd}@:{CGSize=dd}")
        .inst("convertSizeFromBacking:", v_size_from_backing as *const (), "{CGSize=dd}@:{CGSize=dd}")
        .inst("convertRectToBacking:", v_rect_to_backing as *const (), "{CGRect=dddd}@:{CGRect=dddd}")
        .inst("convertRectFromBacking:", v_rect_from_backing as *const (), "{CGRect=dddd}@:{CGRect=dddd}")
        .inst("convertPointToLayer:", v_identity_p as *const (), "{CGPoint=dd}@:{CGPoint=dd}")
        .inst("convertPointFromLayer:", v_identity_p as *const (), "{CGPoint=dd}@:{CGPoint=dd}")
        .inst("convertRectToLayer:", v_identity_r as *const (), "{CGRect=dddd}@:{CGRect=dddd}")
        .inst("convertRectFromLayer:", v_identity_r as *const (), "{CGRect=dddd}@:{CGRect=dddd}")
        .inst("backingAlignedRect:options:", v_aligned as *const (), "{CGRect=dddd}@:{CGRect=dddd}Q")
        .inst("centerScanRect:", v_aligned as *const (), "{CGRect=dddd}@:{CGRect=dddd}")
        .inst("visibleRect", v_visible as *const (), "{CGRect=dddd}@:")
        .inst("enclosingScrollView", v_enclosing_scroll as *const (), "@@:")
        .inst("inputContext", v_input_context as *const (), "@@:")
        .inst("setNextKeyView:", v_set_next_key as *const (), "v@:@")
        .inst("nextKeyView", v_next_key as *const (), "@@:")
        .inst("nextValidKeyView", v_next_key as *const (), "@@:")
        .inst("needsPanelToBecomeKey", ret_no as *const (), "B@:")
        .inst("setFocusRingType:", v_set_focus as *const (), "v@:Q")
        .inst("focusRingType", v_focus as *const (), "Q@:")
        .inst("drawFocusRingMask", nop as *const (), "v@:")
        .inst("focusRingMaskBounds", v_bounds as *const (), "{CGRect=dddd}@:")
        .inst("intrinsicContentSize", v_intrinsic as *const (), "{CGSize=dd}@:")
        .inst("fittingSize", v_fitting_size as *const (), "{CGSize=dd}@:")
        .inst("invalidateIntrinsicContentSize", nop as *const (), "v@:")
        .inst("translatesAutoresizingMaskIntoConstraints", v_translates as *const (), "B@:")
        .inst("setTranslatesAutoresizingMaskIntoConstraints:", v_set_translates as *const (), "v@:B")
        .inst("constraints", v_constraints as *const (), "@@:")
        .inst("addConstraint:", v_add_constraint as *const (), "v@:@")
        .inst("addConstraints:", v_add_constraints as *const (), "v@:@")
        .inst("removeConstraint:", v_rm_constraint as *const (), "v@:@")
        .inst("removeConstraints:", v_rm_constraints as *const (), "v@:@")
        .inst("needsUpdateConstraints", ret_no as *const (), "B@:")
        .inst("setNeedsUpdateConstraints:", nop1 as *const (), "v@:B")
        .inst("updateConstraints", nop as *const (), "v@:")
        .inst("updateConstraintsForSubtreeIfNeeded", nop as *const (), "v@:")
        .inst("leadingAnchor", v_leading_anchor as *const (), "@@:")
        .inst("trailingAnchor", v_trailing_anchor as *const (), "@@:")
        .inst("leftAnchor", v_left_anchor as *const (), "@@:")
        .inst("rightAnchor", v_right_anchor as *const (), "@@:")
        .inst("centerXAnchor", v_center_x_anchor as *const (), "@@:")
        .inst("topAnchor", v_top_anchor as *const (), "@@:")
        .inst("bottomAnchor", v_bottom_anchor as *const (), "@@:")
        .inst("centerYAnchor", v_center_y_anchor as *const (), "@@:")
        .inst("firstBaselineAnchor", v_first_baseline_anchor as *const (), "@@:")
        .inst("lastBaselineAnchor", v_last_baseline_anchor as *const (), "@@:")
        .inst("widthAnchor", v_width_anchor as *const (), "@@:")
        .inst("heightAnchor", v_height_anchor as *const (), "@@:")
        .inst("addLayoutGuide:", v_add_layout_guide as *const (), "v@:@")
        .inst("removeLayoutGuide:", v_rm_layout_guide as *const (), "v@:@")
        .inst("layoutGuides", v_layout_guides as *const (), "@@:")
        .inst("safeAreaLayoutGuide", v_safe_area_guide as *const (), "@@:")
        .inst("layoutMarginsGuide", v_margins_guide as *const (), "@@:")
        .inst("contentHuggingPriorityForOrientation:", v_hugging as *const (), "f@:q")
        .inst("setContentHuggingPriority:forOrientation:", v_set_hugging as *const (), "v@:fq")
        .inst("contentCompressionResistancePriorityForOrientation:", v_comp_res as *const (), "f@:q")
        .inst("setContentCompressionResistancePriority:forOrientation:", v_set_comp_res as *const (), "v@:fq")
        .inst("alignmentRectForFrame:", v_identity_r as *const (), "{CGRect=dddd}@:{CGRect=dddd}")
        .inst("frameForAlignmentRect:", v_identity_r as *const (), "{CGRect=dddd}@:{CGRect=dddd}")
        .inst("firstBaselineOffsetFromTop", v_zero_f as *const (), "d@:")
        .inst("lastBaselineOffsetFromBottom", v_zero_f as *const (), "d@:")
        .inst("baselineOffsetFromBottom", v_zero_f as *const (), "d@:")
        .inst("setAppearance:", v_set_appearance as *const (), "v@:@")
        .inst("appearance", v_appearance as *const (), "@@:")
        .inst("effectiveAppearance", v_effective_appearance as *const (), "@@:")
        .inst("menuForEvent:", v_menu_for_event as *const (), "@@:@")
        .inst("bitmapImageRepForCachingDisplayInRect:", v_bitmap_for_cache as *const (), "@@:{CGRect=dddd}")
        .inst("cacheDisplayInRect:toBitmapImageRep:", v_cache_display as *const (), "v@:{CGRect=dddd}@")
        .inst("allowsVibrancy", ret_no as *const (), "B@:")
        .inst("inLiveResize", v_in_live_resize as *const (), "B@:")
        .inst("preservesContentDuringLiveResize", ret_yes as *const (), "B@:")
        .inst("viewWillStartLiveResize", nop as *const (), "v@:")
        .inst("viewDidEndLiveResize", nop as *const (), "v@:")
        .inst("prepareForReuse", nop as *const (), "v@:")
        .inst("dealloc", v_dealloc as *const (), "v@:");
    let _ = sub("NSVisualEffectView", "NSView")
        .inst("initWithCoder:", vev_init_coder as *const (), "@@:@")
        .inst("material", vev_material as *const (), "q@:")
        .inst("setMaterial:", vev_set_material as *const (), "v@:q")
        .inst("blendingMode", vev_blending as *const (), "q@:")
        .inst("setBlendingMode:", vev_set_blending as *const (), "v@:q")
        .inst("state", vev_state as *const (), "q@:")
        .inst("setState:", vev_set_state as *const (), "v@:q")
        .inst("isEmphasized", vev_emphasized as *const (), "B@:")
        .inst("setEmphasized:", vev_set_emphasized as *const (), "v@:B")
        .inst("maskImage", ret_zero as *const (), "@@:")
        .inst("setMaskImage:", nop1 as *const (), "v@:@")
        .inst("interiorBackgroundStyle", ret_zero as *const (), "q@:")
        .inst("drawRect:", vev_draw_rect as *const (), "v@:{CGRect=dddd}");
    let _ = sub("_NSCornerView", "NSView");
    let _ = root("NSTrackingArea")
        .inst("initWithRect:options:owner:userInfo:", track_init as *const (), "@@:{CGRect=dddd}Q@@")
        .inst("rect", track_rect as *const (), "{CGRect=dddd}@:")
        .inst("options", track_opts as *const (), "Q@:")
        .inst("owner", track_owner as *const (), "@@:")
        .inst("userInfo", track_user as *const (), "@@:");

    let _ = root("NSLayoutConstraint")
        .meta("activateConstraints:", lc_activate as *const (), "v@:@")
        .meta("deactivateConstraints:", lc_deactivate as *const (), "v@:@")
        .meta("constraintWithItem:attribute:relatedBy:toItem:attribute:multiplier:constant:", lc_make as *const (), "@@:@qq@qdd")
        .meta("constraintsWithVisualFormat:options:metrics:views:", lc_vfl as *const (), "@@:@Q@@")
        .inst("initWithCoder:", lc_init_coder as *const (), "@@:@")
        .inst("isActive", lc_active as *const (), "B@:")
        .inst("setActive:", lc_set_active as *const (), "v@:B")
        .inst("constant", lc_const as *const (), "d@:")
        .inst("setConstant:", lc_set_const as *const (), "v@:d")
        .inst("priority", lc_prio as *const (), "f@:")
        .inst("setPriority:", lc_set_prio as *const (), "v@:f")
        .inst("multiplier", lc_mult as *const (), "d@:")
        .inst("firstItem", lc_first as *const (), "@@:")
        .inst("secondItem", lc_second as *const (), "@@:")
        .inst("firstAttribute", lc_first_attr as *const (), "q@:")
        .inst("secondAttribute", lc_second_attr as *const (), "q@:")
        .inst("relation", lc_relation as *const (), "q@:")
        .inst("identifier", lc_ident as *const (), "@@:")
        .inst("setIdentifier:", lc_set_ident as *const (), "v@:@")
        .inst("shouldBeArchived", ret_no as *const (), "B@:")
        .inst("setShouldBeArchived:", nop1 as *const (), "v@:B");

    let _ = root("NSLayoutAnchor")
        .inst("item", la_item as *const (), "@@:")
        .inst("name", la_name as *const (), "@@:")
        .inst("hasAmbiguousLayout", ret_no as *const (), "B@:")
        .inst("constraintEqualToAnchor:", la_eq as *const (), "@@:@")
        .inst("constraintEqualToAnchor:constant:", la_eq_c as *const (), "@@:@d")
        .inst("constraintGreaterThanOrEqualToAnchor:", la_ge as *const (), "@@:@")
        .inst("constraintGreaterThanOrEqualToAnchor:constant:", la_ge_c as *const (), "@@:@d")
        .inst("constraintLessThanOrEqualToAnchor:", la_le as *const (), "@@:@")
        .inst("constraintLessThanOrEqualToAnchor:constant:", la_le_c as *const (), "@@:@d");
    let _ = sub("NSLayoutXAxisAnchor", "NSLayoutAnchor")
        .inst("constraintEqualToSystemSpacingAfterAnchor:multiplier:", la_sys_eq as *const (), "@@:@d")
        .inst("constraintGreaterThanOrEqualToSystemSpacingAfterAnchor:multiplier:", la_sys_ge as *const (), "@@:@d")
        .inst("constraintLessThanOrEqualToSystemSpacingAfterAnchor:multiplier:", la_sys_le as *const (), "@@:@d");
    let _ = sub("NSLayoutYAxisAnchor", "NSLayoutAnchor")
        .inst("constraintEqualToSystemSpacingBelowAnchor:multiplier:", la_sys_eq as *const (), "@@:@d")
        .inst("constraintGreaterThanOrEqualToSystemSpacingBelowAnchor:multiplier:", la_sys_ge as *const (), "@@:@d")
        .inst("constraintLessThanOrEqualToSystemSpacingBelowAnchor:multiplier:", la_sys_le as *const (), "@@:@d");
    let _ = sub("NSLayoutDimension", "NSLayoutAnchor")
        .inst("constraintEqualToConstant:", la_dim_eq_c as *const (), "@@:d")
        .inst("constraintGreaterThanOrEqualToConstant:", la_dim_ge_c as *const (), "@@:d")
        .inst("constraintLessThanOrEqualToConstant:", la_dim_le_c as *const (), "@@:d")
        .inst("constraintEqualToAnchor:multiplier:", la_eq_m as *const (), "@@:@d")
        .inst("constraintEqualToAnchor:multiplier:constant:", la_eq_mc as *const (), "@@:@dd")
        .inst("constraintGreaterThanOrEqualToAnchor:multiplier:", la_ge_m as *const (), "@@:@d")
        .inst("constraintGreaterThanOrEqualToAnchor:multiplier:constant:", la_ge_mc as *const (), "@@:@dd")
        .inst("constraintLessThanOrEqualToAnchor:multiplier:", la_le_m as *const (), "@@:@d")
        .inst("constraintLessThanOrEqualToAnchor:multiplier:constant:", la_le_mc as *const (), "@@:@dd");

    let _ = root("NSLayoutGuide")
        .inst("initWithCoder:", lg_init_coder as *const (), "@@:@")
        .inst("frame", lg_frame as *const (), "{CGRect=dddd}@:")
        .inst("owningView", lg_owning_view as *const (), "@@:")
        .inst("setOwningView:", lg_set_owning_view as *const (), "v@:@")
        .inst("identifier", lg_ident as *const (), "@@:")
        .inst("setIdentifier:", lg_set_ident as *const (), "v@:@")
        .inst("leadingAnchor", v_leading_anchor as *const (), "@@:")
        .inst("trailingAnchor", v_trailing_anchor as *const (), "@@:")
        .inst("leftAnchor", v_left_anchor as *const (), "@@:")
        .inst("rightAnchor", v_right_anchor as *const (), "@@:")
        .inst("centerXAnchor", v_center_x_anchor as *const (), "@@:")
        .inst("topAnchor", v_top_anchor as *const (), "@@:")
        .inst("bottomAnchor", v_bottom_anchor as *const (), "@@:")
        .inst("centerYAnchor", v_center_y_anchor as *const (), "@@:")
        .inst("widthAnchor", v_width_anchor as *const (), "@@:")
        .inst("heightAnchor", v_height_anchor as *const (), "@@:");
    let _ = sub("IBNSViewAutolayoutGuide", "NSLayoutGuide");
    let _ = root("NSAnimationContext")
        .meta("beginGrouping", anim_ctx_begin as *const (), "v@:")
        .meta("endGrouping", anim_ctx_end as *const (), "v@:")
        .meta("currentContext", anim_ctx_current as *const (), "@@:")
        .meta("runAnimationGroup:completionHandler:", anim_ctx_run_comp as *const (), "v@:@?@?")
        .meta("runAnimationGroup:", anim_ctx_run as *const (), "v@:@?")
        .inst("duration", anim_ctx_dur as *const (), "d@:")
        .inst("setDuration:", anim_ctx_set_dur as *const (), "v@:d")
        .inst("timingFunction", anim_ctx_tf as *const (), "@@:")
        .inst("setTimingFunction:", anim_ctx_set_tf as *const (), "v@:@")
        .inst("allowsImplicitAnimation", anim_ctx_imp as *const (), "B@:")
        .inst("setAllowsImplicitAnimation:", anim_ctx_set_imp as *const (), "v@:B")
        .inst("completionHandler", anim_ctx_comp as *const (), "@?@:")
        .inst("setCompletionHandler:", anim_ctx_set_comp as *const (), "v@:@?");
}

unsafe extern "C" fn ret_yes2(_: u64, _: u64, _: u64, _: u64) -> u64 { 1 }
unsafe extern "C" fn ret_no1(_: u64, _: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn ret_no2(_: u64, _: u64, _: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn ret_zero2(_: u64, _: u64, _: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn ret_zero3(_: u64, _: u64, _: u64, _: u64, _: u64) -> u64 { 0 }
unsafe extern "C" fn ret_yes_r(_: u64, _: u64, _: NSRect) -> u64 { 1 }
unsafe extern "C" fn ret_no_r(_: u64, _: u64, _: NSRect) -> u64 { 0 }
unsafe extern "C" fn ret_zero_r(_: u64, _: u64, _: NSRect) -> u64 { 0 }
unsafe extern "C" fn nop_r(_: u64, _: u64, _: NSRect) {}
unsafe extern "C" fn nop_r_o(_: u64, _: u64, _: NSRect, _: u64) {}
unsafe extern "C" fn nop_p(_: u64, _: u64, _: NSPoint) {}
unsafe extern "C" fn nop_s(_: u64, _: u64, _: NSSize) {}
unsafe extern "C" fn nop_fq(_: u64, _: u64, _: f32, _: i64) {}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Insets {
    pub top: f64,
    pub left: f64,
    pub bottom: f64,
    pub right: f64,
}
unsafe extern "C" fn v_zero_insets(_: u64, _: u64) -> Insets { Insets { top: 0.0, left: 0.0, bottom: 0.0, right: 0.0 } }
unsafe extern "C" fn nop_insets(_: u64, _: u64, _: Insets) {}
unsafe extern "C" fn empty_arr(_: u64, _: u64) -> u64 { empty_array() }

unsafe extern "C" fn resp_next(this: u64, _: u64) -> u64 {
    // An explicit next responder (e.g. a view controller) wins.
    if let Some(n) = NEXT.lock().unwrap_or_else(|e| e.into_inner()).get(&this) {
        return *n;
    }
    if let Some(v) = st_get::<ViewState>(this) {
        if v.superview != 0 {
            return v.superview;
        }
        return v.window;
    }
    0
}

static NEXT: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, u64>>> = std::sync::LazyLock::new(Default::default);
static MENUS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, u64>>> = std::sync::LazyLock::new(Default::default);

unsafe extern "C" fn resp_set_next(this: u64, _: u64, n: u64) {
    let mut g = NEXT.lock().unwrap_or_else(|e| e.into_inner());
    if n == 0 { g.remove(&this); } else { g.insert(this, n); }
}
unsafe extern "C" fn resp_menu(this: u64, _: u64) -> u64 {
    MENUS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).copied().unwrap_or(0)
}
unsafe extern "C" fn resp_set_menu(this: u64, _: u64, m: u64) {
    retain_obj(m);
    let old = {
        let mut g = MENUS.lock().unwrap_or_else(|e| e.into_inner());
        if m == 0 { g.remove(&this) } else { g.insert(this, m) }
    };
    if let Some(o) = old {
        if o != m {
            release_obj(o);
        }
    }
}

/// Forget responder side-table entries for a deallocated responder.
pub fn forget_responder(obj: u64) {
    NEXT.lock().unwrap_or_else(|e| e.into_inner()).remove(&obj);
    MENUS.lock().unwrap_or_else(|e| e.into_inner()).remove(&obj);
}
unsafe extern "C" fn resp_undo(this: u64, _: u64) -> u64 {
    let n = unsafe { objc::msg_send(this, "nextResponder", &[]) };
    if n != 0 && n != this { unsafe { objc::msg_send(n, "undoManager", &[]) } } else { 0 }
}
unsafe extern "C" fn resp_forward(this: u64, sel: u64, ev: u64) {
    let n = unsafe { objc::msg_send(this, "nextResponder", &[]) };
    if n != 0 && n != this {
        unsafe { objc::msg_send_sel(n, sel, &[ev]) };
    } else if sel_name(sel) == "keyDown:" {
        unsafe { objc::msg_send(this, "noResponderFor:", &[sel]) };
    }
}
unsafe extern "C" fn resp_interpret(this: u64, _: u64, events: u64) {
    let ctx = if responds(this, "inputContext") { unsafe { objc::msg_send(this, "inputContext", &[]) } } else { 0 };
    let n = unsafe { objc::msg_send(events, "count", &[]) };
    for i in 0..n {
        let ev = unsafe { objc::msg_send(events, "objectAtIndex:", &[i]) };
        if ctx != 0 {
            unsafe { objc::msg_send(ctx, "handleEvent:", &[ev]) };
        } else {
            interpret_key(this, ev);
        }
    }
}
unsafe extern "C" fn resp_do_command(this: u64, _: u64, sel: u64) {
    // Walk the responder chain for an implementation.
    let mut r = this;
    for _ in 0..64 {
        if r == 0 {
            break;
        }
        if unsafe { objc::msg_send(r, "respondsToSelector:", &[sel]) } != 0 {
            unsafe { objc::msg_send_sel(r, sel, &[0]) };
            return;
        }
        let n = unsafe { objc::msg_send(r, "nextResponder", &[]) };
        if n == r {
            break;
        }
        r = n;
    }
}
unsafe extern "C" fn resp_try(this: u64, _: u64, sel: u64, arg: u64) -> u64 {
    let mut r = this;
    for _ in 0..64 {
        if r == 0 {
            return 0;
        }
        if unsafe { objc::msg_send(r, "respondsToSelector:", &[sel]) } != 0 {
            unsafe { objc::msg_send_sel(r, sel, &[arg]) };
            return 1;
        }
        r = unsafe { objc::msg_send(r, "nextResponder", &[]) };
    }
    0
}
unsafe extern "C" fn init_coder_resp(this: u64, _: u64, _coder: u64) -> u64 { this }

// --- NSView -----------------------------------------------------------------

unsafe extern "C" fn init_frame(this: u64, _: u64, r: NSRect) -> u64 {
    if let Some(v) = vs(this) {
        v.frame = r;
        v.bounds = rect(0.0, 0.0, r.size.width, r.size.height);
    }
    this
}
unsafe extern "C" fn init_zero(this: u64, _: u64) -> u64 {
    unsafe { send_r(this, "initWithFrame:", zero_rect()) }
}
pub(super) unsafe extern "C" fn init_coder_view(this: u64, _: u64, coder: u64) -> u64 {
    let r = super::nib::coder_rect(coder, "NSFrame").or_else(|| super::nib::coder_size(coder, "NSFrameSize").map(|s| rect(0.0, 0.0, s.width, s.height))).unwrap_or_else(zero_rect);
    let this = unsafe { send_r(this, "initWithFrame:", r) };
    let subs = super::nib::coder_object(coder, "NSSubviews");
    if subs != 0 {
        let n = unsafe { objc::msg_send(subs, "count", &[]) };
        for i in 0..n {
            let s = unsafe { objc::msg_send(subs, "objectAtIndex:", &[i]) };
            add_subview(this, s, None);
        }
    }
    let flags = super::nib::coder_int(coder, "NSvFlags").unwrap_or(0) as u64;
    let no_translate = super::nib::coder_bool(coder, "NSDoNotTranslateAutoresizingMask").unwrap_or(false);
    let hug = super::nib::coder_size(coder, "NSHuggingPriority");
    let comp = super::nib::coder_size(coder, "NSAntiCompressionPriority");
    let app = super::nib::coder_object(coder, "NSAppearance");
    if let Some(v) = vs(this) {
        v.autoresizing = flags & 0x3f;
        v.hidden = flags & 0x80000000 != 0;
        if no_translate {
            v.translates = false;
        }
        if let Some(h) = hug {
            v.hugging = [h.width as f32, h.height as f32];
        }
        if let Some(c) = comp {
            v.comp_res = [c.width as f32, c.height as f32];
        }
        if app != 0 {
            retain_obj(app);
            v.appearance = app;
        }
    }
    let guides = super::nib::coder_object(coder, "NSViewLayoutGuides");
    if guides != 0 {
        let n = unsafe { objc::msg_send(guides, "count", &[]) };
        for i in 0..n {
            let g = unsafe { objc::msg_send(guides, "objectAtIndex:", &[i]) };
            if g != 0 {
                unsafe { v_add_layout_guide(this, 0, g) };
            }
        }
    }
    let safe_g = super::nib::coder_object(coder, "IBNSSafeAreaLayoutGuide");
    if safe_g != 0 {
        unsafe { v_add_layout_guide(this, 0, safe_g) };
        if let Some(v) = vs(this) {
            v.safe_area_guide = safe_g;
        }
    }
    let marg_g = super::nib::coder_object(coder, "IBNSLayoutMarginsGuide");
    if marg_g != 0 {
        if let Some(gs) = lgs(marg_g) {
            gs.is_margins = true;
        }
        unsafe { v_add_layout_guide(this, 0, marg_g) };
        if let Some(v) = vs(this) {
            v.margins_guide = marg_g;
        }
    }
    let cstrs = super::nib::coder_object(coder, "NSViewConstraints");
    if cstrs != 0 {
        unsafe { v_add_constraints(this, 0, cstrs) };
    }
    this
}
unsafe extern "C" fn v_frame(this: u64, _: u64) -> NSRect { frame(this) }
unsafe extern "C" fn v_set_frame(this: u64, _: u64, r: NSRect) {
    let old = frame(this);
    if old.origin.x != r.origin.x || old.origin.y != r.origin.y {
        unsafe { send_p(this, "setFrameOrigin:", r.origin) };
    }
    if old.size.width != r.size.width || old.size.height != r.size.height {
        unsafe { send_s(this, "setFrameSize:", r.size) };
    }
}
unsafe extern "C" fn v_set_origin(this: u64, _: u64, p: NSPoint) {
    super::window::invalidate_view(this);
    let posts = match vs(this) {
        Some(v) => {
            v.frame.origin = p;
            v.post_frame
        }
        None => return,
    };
    sync_layer_geometry(this);
    super::window::invalidate_view(this);
    if posts {
        post_notification("NSViewFrameDidChangeNotification", this);
    }
}
unsafe extern "C" fn v_set_size(this: u64, _: u64, s: NSSize) {
    super::window::invalidate_view(this);
    let (old, posts, auto) = match vs(this) {
        Some(v) => {
            let old = v.frame.size;
            let bscale_w = if old.width != 0.0 { v.bounds.size.width / old.width } else { 1.0 };
            let bscale_h = if old.height != 0.0 { v.bounds.size.height / old.height } else { 1.0 };
            v.frame.size = s;
            v.bounds.size = size(s.width * bscale_w.max(0.0), s.height * bscale_h.max(0.0));
            if old.width == 0.0 || old.height == 0.0 {
                v.bounds.size = s;
            }
            v.needs_display = true;
            v.needs_layout = true;
            (old, v.post_frame, v.autoresizes)
        }
        None => return,
    };
    if auto && (old.width != s.width || old.height != s.height) {
        unsafe { send_s(this, "resizeSubviewsWithOldSize:", old) };
    }
    sync_layer_geometry(this);
    super::window::invalidate_view(this);
    super::window::view_resized(this);
    if posts {
        post_notification("NSViewFrameDidChangeNotification", this);
    }
}
unsafe extern "C" fn v_set_rotation(this: u64, _: u64, r: f64) {
    if let Some(v) = vs(this) { v.frame_rotation = r; }
}
unsafe extern "C" fn v_rotation(this: u64, _: u64) -> f64 { vs(this).map(|v| v.frame_rotation).unwrap_or(0.0) }
unsafe extern "C" fn v_bounds(this: u64, _: u64) -> NSRect { bounds(this) }
unsafe extern "C" fn v_set_bounds(this: u64, _: u64, r: NSRect) {
    if let Some(v) = vs(this) {
        v.bounds = r;
        v.needs_display = true;
    }
    super::window::invalidate_view(this);
    post_notification("NSViewBoundsDidChangeNotification", this);
}
unsafe extern "C" fn v_bounds_origin(this: u64, _: u64, p: NSPoint) {
    if let Some(v) = vs(this) {
        v.bounds.origin = p;
    }
    super::window::invalidate_view(this);
    post_notification("NSViewBoundsDidChangeNotification", this);
}
unsafe extern "C" fn v_bounds_size(this: u64, _: u64, s: NSSize) {
    if let Some(v) = vs(this) {
        v.bounds.size = s;
    }
    super::window::invalidate_view(this);
}
unsafe extern "C" fn v_translate(this: u64, _: u64, p: NSPoint) {
    if let Some(v) = vs(this) {
        v.bounds.origin.x -= p.x;
        v.bounds.origin.y -= p.y;
    }
}
unsafe extern "C" fn v_super(this: u64, _: u64) -> u64 { superview(this) }
unsafe extern "C" fn v_subs(this: u64, _: u64) -> u64 { array_of(&subviews(this)) }
unsafe extern "C" fn v_set_subs(this: u64, _: u64, arr: u64) {
    for s in subviews(this) {
        remove_from_superview(s, true);
    }
    let n = unsafe { objc::msg_send(arr, "count", &[]) };
    for i in 0..n {
        let s = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) };
        add_subview(this, s, None);
    }
}
unsafe extern "C" fn v_window(this: u64, _: u64) -> u64 { window_of(this) }
unsafe extern "C" fn v_add(this: u64, _: u64, s: u64) { add_subview(this, s, None); }
unsafe extern "C" fn v_add_pos(this: u64, _: u64, s: u64, pos: i64, rel: u64) {
    let subs = subviews(this);
    let idx = if rel == 0 {
        if pos == 1 { None } else { Some(0) }
    } else {
        let i = subs.iter().position(|x| *x == rel);
        match (i, pos) {
            (Some(i), 1) => Some(i + 1),
            (Some(i), _) => Some(i),
            (None, 1) => None,
            (None, _) => Some(0),
        }
    };
    // Removing first shifts indices when `s` is already a sibling.
    if superview(s) == this {
        remove_from_superview(s, true);
        let subs2 = subviews(this);
        let idx2 = if rel == 0 { idx } else {
            subs2.iter().position(|x| *x == rel).map(|i| if pos == 1 { i + 1 } else { i })
        };
        add_subview(this, s, idx2);
    } else {
        add_subview(this, s, idx);
    }
}
unsafe extern "C" fn v_replace(this: u64, _: u64, old: u64, new: u64) {
    let idx = subviews(this).iter().position(|x| *x == old);
    remove_from_superview(old, true);
    add_subview(this, new, idx);
}
unsafe extern "C" fn v_sort(this: u64, _: u64, f: u64, ctx: u64) {
    if f == 0 {
        return;
    }
    let cmp: extern "C" fn(u64, u64, u64) -> i64 = unsafe { std::mem::transmute(f) };
    if let Some(v) = vs(this) {
        let mut subs = v.subviews.clone();
        subs.sort_by(|a, b| match cmp(*a, *b, ctx) {
            x if x < 0 => std::cmp::Ordering::Less,
            0 => std::cmp::Ordering::Equal,
            _ => std::cmp::Ordering::Greater,
        });
        if let Some(v) = vs(this) {
            v.subviews = subs;
        }
    }
    super::window::invalidate_view(this);
}
unsafe extern "C" fn v_remove(this: u64, _: u64) { remove_from_superview(this, true); }
unsafe extern "C" fn v_desc(this: u64, _: u64, other: u64) -> u64 {
    let mut c = this;
    for _ in 0..256 {
        if c == 0 {
            return 0;
        }
        if c == other {
            return 1;
        }
        c = superview(c);
    }
    0
}
unsafe extern "C" fn v_ancestor(this: u64, _: u64, other: u64) -> u64 {
    let mut a = Vec::new();
    let mut c = this;
    while c != 0 && a.len() < 256 {
        a.push(c);
        c = superview(c);
    }
    let mut c = other;
    for _ in 0..256 {
        if c == 0 {
            return 0;
        }
        if a.contains(&c) {
            return c;
        }
        c = superview(c);
    }
    0
}
unsafe extern "C" fn v_opaque_ancestor(this: u64, _: u64) -> u64 {
    let mut c = this;
    let mut last = this;
    for _ in 0..256 {
        if c == 0 {
            return last;
        }
        if unsafe { objc::msg_send(c, "isOpaque", &[]) } != 0 {
            return c;
        }
        last = c;
        c = superview(c);
    }
    last
}
unsafe extern "C" fn v_needs(this: u64, _: u64, flag: u64) {
    if flag != 0 {
        set_needs_display(this, None);
    } else if let Some(v) = vs(this) {
        v.needs_display = false;
    }
}
unsafe extern "C" fn v_needs_rect(this: u64, _: u64, r: NSRect) { set_needs_display(this, Some(r)); }
unsafe extern "C" fn v_needs_get(this: u64, _: u64) -> u64 { yes(vs(this).map(|v| v.needs_display).unwrap_or(false)) }
unsafe extern "C" fn v_display(this: u64, _: u64) {
    let w = window_of(this);
    if w != 0 {
        set_needs_display(this, None);
        super::window::display_now(w);
    }
}
unsafe extern "C" fn v_display_rect(this: u64, _: u64, r: NSRect) {
    let w = window_of(this);
    if w != 0 {
        set_needs_display(this, Some(r));
        super::window::display_now(w);
    }
}
unsafe extern "C" fn v_display_in_ctx(this: u64, _: u64, r: NSRect, gctx: u64) {
    let ctx = graphics::cg_of(gctx);
    if ctx.is_null() {
        return;
    }
    // Draw this view's subtree with its own origin at the context origin.
    let t = to_window(this).inverse();
    let local = to_window(this);
    let _ = local;
    unsafe { cg::CGContextSaveGState(ctx) };
    let parent = to_super(this).inverse();
    draw_tree(this, ctx, to_super(this).apply_rect(r), parent.then_outer(Aff::ID));
    let _ = t;
    unsafe { cg::CGContextRestoreGState(ctx) };
}
unsafe extern "C" fn v_draw(_: u64, _: u64, _: NSRect) {}
unsafe extern "C" fn v_lock_focus(this: u64, _: u64) {
    let w = window_of(this);
    let ctx = super::window::backing_context(w);
    if ctx.is_null() {
        graphics::push(std::ptr::null(), false);
        return;
    }
    unsafe {
        cg::CGContextSaveGState(ctx);
        cg::CGContextConcatCTM(ctx, to_window(this).cg());
    }
    graphics::push(ctx, flipped(this));
    super::window::add_dirty(w, window_rect(this));
}
unsafe extern "C" fn v_lock_focus_b(this: u64, s: u64) -> u64 {
    unsafe { v_lock_focus(this, s) };
    1
}
unsafe extern "C" fn v_unlock_focus(this: u64, _: u64) {
    let ctx = graphics::current_cg();
    graphics::pop();
    if !ctx.is_null() {
        unsafe { cg::CGContextRestoreGState(ctx) };
    }
}
unsafe extern "C" fn v_rects_drawn(this: u64, _: u64, rects: *mut *const NSRect, count: *mut i64) {
    thread_local! {
        static R: std::cell::Cell<NSRect> = const { std::cell::Cell::new(NSRect { origin: crate::frameworks::coregraphics::cg::geom::CGPoint { x: 0.0, y: 0.0 }, size: crate::frameworks::coregraphics::cg::geom::CGSize { width: 0.0, height: 0.0 } }) };
    }
    let b = visible_rect(this);
    R.with(|c| {
        c.set(b);
        if !rects.is_null() {
            unsafe { *rects = c.as_ptr() };
        }
    });
    if !count.is_null() {
        unsafe { *count = 1 };
    }
}
unsafe extern "C" fn v_hit(this: u64, _: u64, p: NSPoint) -> u64 { default_hit(this, p) }
unsafe extern "C" fn v_mouse_in(_: u64, _: u64, p: NSPoint, r: NSRect) -> u64 { yes(contains(r, p)) }
unsafe extern "C" fn v_set_clips(this: u64, _: u64, on: u8) {
    if let Some(s) = vs(this) { s.clips_to_bounds = on != 0; }
}
unsafe extern "C" fn v_clips(this: u64, _: u64) -> u64 {
    yes(vs(this).map(|s| s.clips_to_bounds).unwrap_or(false))
}
unsafe extern "C" fn v_set_edr(this: u64, _: u64, on: u8) {
    if let Some(s) = vs(this) { s.wants_edr = on != 0; }
}
unsafe extern "C" fn v_edr(this: u64, _: u64) -> u64 {
    yes(vs(this).map(|s| s.wants_edr).unwrap_or(false))
}
unsafe extern "C" fn v_set_post_bounds(this: u64, _: u64, on: u8) {
    if let Some(s) = vs(this) { s.post_bounds = on != 0; }
}
unsafe extern "C" fn v_post_bounds(this: u64, _: u64) -> u64 {
    yes(vs(this).map(|s| s.post_bounds).unwrap_or(false))
}
unsafe extern "C" fn v_set_accepts_touch(this: u64, _: u64, on: u8) {
    if let Some(s) = vs(this) { s.accepts_touch = on != 0; }
}
unsafe extern "C" fn v_accepts_touch(this: u64, _: u64) -> u64 {
    yes(vs(this).map(|s| s.accepts_touch).unwrap_or(false))
}
unsafe extern "C" fn v_set_touch_types(this: u64, _: u64, m: u64) {
    if let Some(s) = vs(this) { s.allowed_touch_types = m; }
}
unsafe extern "C" fn v_touch_types(this: u64, _: u64) -> u64 {
    vs(this).map(|s| s.allowed_touch_types).unwrap_or(0)
}
unsafe extern "C" fn v_can_draw_conc(this: u64, _: u64) -> u64 {
    yes(vs(this).map(|s| s.can_draw_concurrently).unwrap_or(false))
}
unsafe extern "C" fn v_set_can_draw_conc(this: u64, _: u64, on: u8) {
    if let Some(s) = vs(this) { s.can_draw_concurrently = on != 0; }
}
unsafe extern "C" fn v_hidden(this: u64, _: u64) -> u64 { yes(vs(this).map(|v| v.hidden).unwrap_or(false)) }
unsafe extern "C" fn v_hidden_anc(this: u64, _: u64) -> u64 {
    let mut c = this;
    for _ in 0..256 {
        if c == 0 {
            return 0;
        }
        if vs(c).map(|v| v.hidden).unwrap_or(false) {
            return 1;
        }
        c = superview(c);
    }
    0
}
unsafe extern "C" fn v_set_hidden(this: u64, _: u64, h: u8) {
    let changed = match vs(this) {
        Some(v) => {
            let c = v.hidden != (h != 0);
            v.hidden = h != 0;
            c
        }
        None => false,
    };
    if changed {
        super::window::invalidate_view(this);
        if let Some(l) = vs(this).map(|v| v.layer).filter(|l| *l != 0) {
            unsafe { objc::msg_send(l, "setHidden:", &[h as u64]) };
        }
        tell(this, if h != 0 { "viewDidHide" } else { "viewDidUnhide" }, &[]);
    }
}
unsafe extern "C" fn v_alpha(this: u64, _: u64, a: f64) {
    if let Some(v) = vs(this) {
        v.alpha = a;
    }
    super::window::invalidate_view(this);
}
unsafe extern "C" fn v_alpha_get(this: u64, _: u64) -> f64 { vs(this).map(|v| v.alpha).unwrap_or(1.0) }
unsafe extern "C" fn v_wants(this: u64, _: u64, w: u8) {
    if let Some(v) = vs(this) {
        v.wants_layer = w != 0;
    }
    if w != 0 {
        ensure_layer(this);
    }
}
unsafe extern "C" fn v_wants_get(this: u64, _: u64) -> u64 { yes(vs(this).map(|v| v.wants_layer || v.layer != 0).unwrap_or(false)) }
unsafe extern "C" fn v_display_link(_this: u64, _: u64, target: u64, sel: u64) -> u64 {
    crate::frameworks::quartzcore::anim::create_display_link(target, sel)
}
unsafe extern "C" fn v_layer(this: u64, _: u64) -> u64 { vs(this).map(|v| v.layer).unwrap_or(0) }
unsafe extern "C" fn v_set_layer(this: u64, _: u64, layer: u64) {
    retain_obj(layer);
    let old = vs(this).map(|v| v.layer).unwrap_or(0);
    if let Some(v) = vs(this) {
        v.layer = layer;
    }
    if old != 0 && old != layer {
        unsafe { objc::msg_send(old, "removeFromSuperlayer", &[]) };
        release_obj(old);
    }
    if layer != 0 {
        sync_layer_geometry(this);
        let pl = vs(superview(this)).map(|p| p.layer).unwrap_or(0);
        if pl != 0 {
            unsafe { objc::msg_send(pl, "addSublayer:", &[layer]) };
        }
        for s in subviews(this) {
            let sl = vs(s).map(|v| v.layer).unwrap_or(0);
            if sl != 0 {
                unsafe { objc::msg_send(layer, "addSublayer:", &[sl]) };
            }
        }
    }
    super::window::invalidate_view(this);
}
unsafe extern "C" fn v_make_layer(_: u64, _: u64) -> u64 {
    let ca = class("CALayer");
    if ca == 0 {
        return 0;
    }
    unsafe { objc::msg_send(ca, "layer", &[]) }
}
unsafe extern "C" fn v_set_policy(this: u64, _: u64, p: i64) {
    if let Some(v) = vs(this) { v.redraw_policy = p; }
}
unsafe extern "C" fn v_policy(this: u64, _: u64) -> i64 { vs(this).map(|v| v.redraw_policy).unwrap_or(0) }
unsafe extern "C" fn v_needs_layout(this: u64, _: u64, f: u64) {
    if let Some(v) = vs(this) { v.needs_layout = f != 0; }
    if f != 0 {
        let w = window_of(this);
        if w != 0 {
            super::window::add_dirty(w, zero_rect());
        }
    }
}
unsafe extern "C" fn v_needs_layout_get(this: u64, _: u64) -> u64 { yes(vs(this).map(|v| v.needs_layout).unwrap_or(false)) }
unsafe extern "C" fn v_layout(this: u64, _: u64) {
    if let Some(v) = vs(this) { v.needs_layout = false; }
    solve_auto_layout_cluster(this);
}

thread_local! {
    static IN_SOLVER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `layoutSubtreeIfNeeded`: solve Auto Layout constraints and run `layout` top-down.
pub fn layout_tree(view: u64) {
    if view == 0 {
        return;
    }
    if !IN_SOLVER.with(|c| c.get()) {
        solve_auto_layout_cluster(view);
    }
    let needs = vs(view).map(|v| v.needs_layout).unwrap_or(false);
    if needs {
        if let Some(v) = vs(view) {
            v.needs_layout = false;
        }
        unsafe { objc::msg_send(view, "layout", &[]) };
    }
    for s in subviews(view) {
        layout_tree(s);
    }
}
unsafe extern "C" fn v_layout_tree(this: u64, _: u64) { layout_tree(this); }

fn register_constraint_ref(item: u64, c: u64) {
    let view = resolve_item_view(item).0;
    if view != 0 {
        if let Some(v) = vs(view) {
            if !v.ref_constraints.contains(&c) {
                v.ref_constraints.push(c);
            }
            v.needs_layout = true;
        }
    }
}

fn mark_constraint_dirty(c: u64) {
    let Some((first, second)) = lcs(c).map(|s| (s.first, s.second)) else { return };
    let v1 = resolve_item_view(first).0;
    let v2 = resolve_item_view(second).0;
    for mut cur in [v1, v2] {
        for _ in 0..64 {
            if cur == 0 {
                break;
            }
            if let Some(v) = vs(cur) {
                v.needs_layout = true;
            }
            let w = window_of(cur);
            if w != 0 {
                super::window::add_dirty(w, zero_rect());
            }
            cur = superview(cur);
        }
    }
}

fn common_ancestor(a: u64, b: u64) -> u64 {
    if a == 0 { return b; }
    if b == 0 || a == b { return a; }
    unsafe { v_ancestor(a, 0, b) }
}

unsafe extern "C" fn v_add_constraint(this: u64, _: u64, c: u64) {
    if c == 0 {
        return;
    }
    let (first, second) = match lcs(c) {
        Some(s) => {
            s.active = true;
            (s.first, s.second)
        }
        None => return,
    };
    register_constraint_ref(first, c);
    register_constraint_ref(second, c);
    let already = vs(this).map(|v| v.constraints.contains(&c)).unwrap_or(false);
    if !already {
        retain_obj(c);
        if let Some(v) = vs(this) {
            v.constraints.push(c);
            v.needs_layout = true;
        }
    }
    mark_constraint_dirty(c);
}
unsafe extern "C" fn v_add_constraints(this: u64, s: u64, arr: u64) {
    if arr == 0 { return; }
    let n = unsafe { objc::msg_send(arr, "count", &[]) };
    for i in 0..n {
        let c = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) };
        unsafe { v_add_constraint(this, s, c) };
    }
}
unsafe extern "C" fn v_rm_constraint(this: u64, _: u64, c: u64) {
    let had = vs(this).map(|v| v.constraints.contains(&c)).unwrap_or(false);
    if let Some(v) = vs(this) { v.constraints.retain(|x| *x != c); v.needs_layout = true; }
    if let Some(s) = lcs(c) { s.active = false; }
    mark_constraint_dirty(c);
    if had { release_obj(c); }
}
unsafe extern "C" fn v_rm_constraints(this: u64, s: u64, arr: u64) {
    if arr == 0 { return; }
    let n = unsafe { objc::msg_send(arr, "count", &[]) };
    for i in 0..n {
        let c = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) };
        unsafe { v_rm_constraint(this, s, c) };
    }
}
unsafe extern "C" fn v_constraints(this: u64, _: u64) -> u64 { array_of(&vs(this).map(|v| v.constraints.clone()).unwrap_or_default()) }
unsafe extern "C" fn v_empty_arr(_: u64, _: u64) -> u64 { empty_array() }

// --- NSVisualEffectView -----------------------------------------------------

#[derive(Default, Clone, Copy)]
struct VisualEffectState {
    material: i64,
    blending: i64,
    state: i64,
    emphasized: bool,
}
static VEV_STATE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, VisualEffectState>>> =
    std::sync::LazyLock::new(Default::default);
fn with_vev<R>(this: u64, f: impl FnOnce(&mut VisualEffectState) -> R) -> R {
    let mut g = VEV_STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(this).or_default())
}
unsafe extern "C" fn vev_init_coder(this: u64, sel: u64, coder: u64) -> u64 {
    let this = unsafe { init_coder_view(this, sel, coder) };
    let mat = super::nib::coder_int(coder, "NSVisualEffectViewMaterial").unwrap_or(0);
    let blend = super::nib::coder_int(coder, "NSVisualEffectViewBlendingMode").unwrap_or(0);
    let st = super::nib::coder_int(coder, "NSVisualEffectViewState").unwrap_or(1);
    with_vev(this, |v| {
        v.material = mat;
        v.blending = blend;
        v.state = st;
    });
    this
}
unsafe extern "C" fn vev_material(this: u64, _: u64) -> i64 { with_vev(this, |v| v.material) }
unsafe extern "C" fn vev_set_material(this: u64, _: u64, m: i64) { with_vev(this, |v| v.material = m); set_needs_display(this, None); }
unsafe extern "C" fn vev_blending(this: u64, _: u64) -> i64 { with_vev(this, |v| v.blending) }
unsafe extern "C" fn vev_set_blending(this: u64, _: u64, b: i64) { with_vev(this, |v| v.blending = b); }
unsafe extern "C" fn vev_state(this: u64, _: u64) -> i64 { with_vev(this, |v| v.state) }
unsafe extern "C" fn vev_set_state(this: u64, _: u64, s: i64) { with_vev(this, |v| v.state = s); set_needs_display(this, None); }
unsafe extern "C" fn vev_emphasized(this: u64, _: u64) -> u64 { yes(with_vev(this, |v| v.emphasized)) }
unsafe extern "C" fn vev_set_emphasized(this: u64, _: u64, e: u8) { with_vev(this, |v| v.emphasized = e != 0); }
unsafe extern "C" fn vev_draw_rect(this: u64, _: u64, _dirty: NSRect) {
    let ctx = graphics::current_cg();
    if ctx.is_null() { return; }
    let mat = with_vev(this, |v| v.material);
    let dark = super::appearance::is_dark();
    let p = graphics::palette();
    // Subtle translucent vibrancy surface matching macOS sidebar / header / under-window materials.
    let rgba = match mat {
        7 => if dark { [p.surface[0] * 0.92, p.surface[1] * 0.92, p.surface[2] * 0.95, 0.96] } else { [0.94, 0.94, 0.955, 0.96] }, // Sidebar
        10 | 3 => if dark { [p.surface[0], p.surface[1], p.surface[2], 0.92] } else { [0.97, 0.97, 0.98, 0.92] }, // HeaderView / Titlebar
        _ => if dark { [p.surface[0], p.surface[1], p.surface[2], 0.65] } else { [0.96, 0.96, 0.97, 0.65] },
    };
    let b = bounds(this);
    unsafe {
        cg::CGContextSetRGBFillColor(ctx, rgba[0], rgba[1], rgba[2], rgba[3]);
        cg::CGContextFillRect(ctx, b);
    }
}

// --- NSLayoutAnchor & NSLayoutGuide & NSLayoutConstraint --------------------

#[derive(Default, Clone, Copy)]
struct AnchorState {
    item: u64,
    attr: i64,
}
fn ans(obj: u64) -> Option<&'static mut AnchorState> {
    st_of::<AnchorState>(obj, "NSLayoutAnchor")
}
fn make_anchor(cls_name: &str, item: u64, attr: i64) -> u64 {
    let o = unsafe { objc::msg_send(class(cls_name), "new", &[]) };
    if let Some(a) = ans(o) {
        a.item = item;
        a.attr = attr;
    }
    objc::push_autorelease(o)
}
unsafe extern "C" fn v_left_anchor(this: u64, _: u64) -> u64 { make_anchor("NSLayoutXAxisAnchor", this, 1) }
unsafe extern "C" fn v_right_anchor(this: u64, _: u64) -> u64 { make_anchor("NSLayoutXAxisAnchor", this, 2) }
unsafe extern "C" fn v_top_anchor(this: u64, _: u64) -> u64 { make_anchor("NSLayoutYAxisAnchor", this, 3) }
unsafe extern "C" fn v_bottom_anchor(this: u64, _: u64) -> u64 { make_anchor("NSLayoutYAxisAnchor", this, 4) }
unsafe extern "C" fn v_leading_anchor(this: u64, _: u64) -> u64 { make_anchor("NSLayoutXAxisAnchor", this, 5) }
unsafe extern "C" fn v_trailing_anchor(this: u64, _: u64) -> u64 { make_anchor("NSLayoutXAxisAnchor", this, 6) }
unsafe extern "C" fn v_width_anchor(this: u64, _: u64) -> u64 { make_anchor("NSLayoutDimension", this, 7) }
unsafe extern "C" fn v_height_anchor(this: u64, _: u64) -> u64 { make_anchor("NSLayoutDimension", this, 8) }
unsafe extern "C" fn v_center_x_anchor(this: u64, _: u64) -> u64 { make_anchor("NSLayoutXAxisAnchor", this, 9) }
unsafe extern "C" fn v_center_y_anchor(this: u64, _: u64) -> u64 { make_anchor("NSLayoutYAxisAnchor", this, 10) }
unsafe extern "C" fn v_last_baseline_anchor(this: u64, _: u64) -> u64 { make_anchor("NSLayoutYAxisAnchor", this, 11) }
unsafe extern "C" fn v_first_baseline_anchor(this: u64, _: u64) -> u64 { make_anchor("NSLayoutYAxisAnchor", this, 12) }

unsafe extern "C" fn la_item(this: u64, _: u64) -> u64 { ans(this).map(|a| a.item).unwrap_or(0) }
unsafe extern "C" fn la_name(this: u64, _: u64) -> u64 {
    let attr = ans(this).map(|a| a.attr).unwrap_or(0);
    let s = match attr {
        1 => "left", 2 => "right", 3 => "top", 4 => "bottom",
        5 => "leading", 6 => "trailing", 7 => "width", 8 => "height",
        9 => "centerX", 10 => "centerY", 11 => "lastBaseline", 12 => "firstBaseline",
        _ => "anchor",
    };
    ns(s)
}

#[derive(Default)]
struct LayoutGuideState {
    owning_view: u64,
    ident: u64,
    is_margins: bool,
}
fn lgs(obj: u64) -> Option<&'static mut LayoutGuideState> {
    st_of::<LayoutGuideState>(obj, "NSLayoutGuide")
}
unsafe extern "C" fn lg_init_coder(this: u64, _: u64, coder: u64) -> u64 {
    let id = super::nib::coder_object(coder, "NSLayoutGuideIdentifier");
    let sys_ty = super::nib::coder_int(coder, "IBNSLayoutGuideSystemType").unwrap_or(0);
    if let Some(s) = lgs(this) {
        if id != 0 {
            retain_obj(id);
            s.ident = id;
            if text(id).contains("Margins") {
                s.is_margins = true;
            }
        }
        if sys_ty == 1 {
            s.is_margins = true;
        }
    }
    this
}
unsafe extern "C" fn lg_owning_view(this: u64, _: u64) -> u64 { lgs(this).map(|s| s.owning_view).unwrap_or(0) }
unsafe extern "C" fn lg_set_owning_view(this: u64, _: u64, v: u64) { if let Some(s) = lgs(this) { s.owning_view = v; } }
unsafe extern "C" fn lg_ident(this: u64, _: u64) -> u64 { lgs(this).map(|s| s.ident).unwrap_or(0) }
unsafe extern "C" fn lg_set_ident(this: u64, _: u64, id: u64) {
    let c = if id != 0 { unsafe { objc::msg_send(id, "copy", &[]) } } else { 0 };
    if let Some(s) = lgs(this) {
        let old = s.ident;
        s.ident = c;
        release_obj(old);
    }
}
unsafe extern "C" fn lg_frame(this: u64, _: u64) -> NSRect {
    let (ov, margins) = lgs(this).map(|s| (s.owning_view, s.is_margins)).unwrap_or((0, false));
    if ov == 0 {
        return zero_rect();
    }
    let b = bounds(ov);
    if margins {
        let mx = 8.0_f64.min(b.size.width * 0.5);
        let my = 8.0_f64.min(b.size.height * 0.5);
        rect(b.origin.x + mx, b.origin.y + my, (b.size.width - 2.0 * mx).max(0.0), (b.size.height - 2.0 * my).max(0.0))
    } else {
        b
    }
}

unsafe extern "C" fn v_add_layout_guide(this: u64, _: u64, g: u64) {
    if g == 0 { return; }
    if let Some(gs) = lgs(g) {
        gs.owning_view = this;
    }
    let already = vs(this).map(|v| v.layout_guides.contains(&g)).unwrap_or(false);
    if !already {
        retain_obj(g);
        if let Some(v) = vs(this) {
            v.layout_guides.push(g);
        }
    }
}
unsafe extern "C" fn v_rm_layout_guide(this: u64, _: u64, g: u64) {
    if g == 0 { return; }
    if let Some(gs) = lgs(g) {
        if gs.owning_view == this {
            gs.owning_view = 0;
        }
    }
    let had = vs(this).map(|v| v.layout_guides.contains(&g)).unwrap_or(false);
    if let Some(v) = vs(this) {
        v.layout_guides.retain(|x| *x != g);
    }
    if had {
        release_obj(g);
    }
}
unsafe extern "C" fn v_layout_guides(this: u64, _: u64) -> u64 {
    array_of(&vs(this).map(|v| v.layout_guides.clone()).unwrap_or_default())
}
unsafe extern "C" fn v_safe_area_guide(this: u64, _: u64) -> u64 {
    let cur = vs(this).map(|v| v.safe_area_guide).unwrap_or(0);
    if cur != 0 {
        return cur;
    }
    let g = unsafe { objc::msg_send(class("NSLayoutGuide"), "new", &[]) };
    if let Some(gs) = lgs(g) {
        gs.owning_view = this;
        gs.is_margins = false;
    }
    unsafe { v_add_layout_guide(this, 0, g) };
    if let Some(v) = vs(this) {
        v.safe_area_guide = g;
    }
    release_obj(g);
    g
}
unsafe extern "C" fn v_margins_guide(this: u64, _: u64) -> u64 {
    let cur = vs(this).map(|v| v.margins_guide).unwrap_or(0);
    if cur != 0 {
        return cur;
    }
    let g = unsafe { objc::msg_send(class("NSLayoutGuide"), "new", &[]) };
    if let Some(gs) = lgs(g) {
        gs.owning_view = this;
        gs.is_margins = true;
    }
    unsafe { v_add_layout_guide(this, 0, g) };
    if let Some(v) = vs(this) {
        v.margins_guide = g;
    }
    release_obj(g);
    g
}

#[derive(Clone)]
struct LayoutConstraintState {
    active: bool,
    constant: f64,
    priority: f32,
    multiplier: f64,
    first: u64,
    first_attr: i64,
    relation: i64,
    second: u64,
    second_attr: i64,
    ident: u64,
}
impl Default for LayoutConstraintState {
    fn default() -> Self {
        Self {
            active: false,
            constant: 0.0,
            priority: 1000.0,
            multiplier: 1.0,
            first: 0,
            first_attr: 0,
            relation: 0,
            second: 0,
            second_attr: 0,
            ident: 0,
        }
    }
}
fn lcs(obj: u64) -> Option<&'static mut LayoutConstraintState> { st_of::<LayoutConstraintState>(obj, "NSLayoutConstraint") }

fn new_constraint(first: u64, fa: i64, rel: i64, second: u64, sa: i64, mult: f64, constant: f64) -> u64 {
    let o = unsafe { objc::msg_send(class("NSLayoutConstraint"), "new", &[]) };
    if let Some(s) = lcs(o) {
        s.first = first;
        s.first_attr = fa;
        s.relation = rel;
        s.second = second;
        s.second_attr = sa;
        s.multiplier = mult;
        s.constant = constant;
    }
    register_constraint_ref(first, o);
    register_constraint_ref(second, o);
    objc::push_autorelease(o)
}

unsafe extern "C" fn lc_init_coder(this: u64, _: u64, c: u64) -> u64 {
    let (first, second) = if let Some(s) = lcs(this) {
        s.constant = super::nib::coder_f64(c, "NSConstantV2")
            .or_else(|| super::nib::coder_f64(c, "NSConstant"))
            .unwrap_or(0.0);
        s.priority = super::nib::coder_f64(c, "NSPriority").unwrap_or(1000.0) as f32;
        s.multiplier = super::nib::coder_f64(c, "NSMultiplier").unwrap_or(1.0);
        s.first = super::nib::coder_object(c, "NSFirstItem");
        s.second = super::nib::coder_object(c, "NSSecondItem");
        s.first_attr = super::nib::coder_int(c, "NSFirstAttributeV2")
            .or_else(|| super::nib::coder_int(c, "NSFirstAttribute"))
            .unwrap_or(0);
        s.second_attr = super::nib::coder_int(c, "NSSecondAttributeV2")
            .or_else(|| super::nib::coder_int(c, "NSSecondAttribute"))
            .unwrap_or(0);
        s.relation = super::nib::coder_int(c, "NSRelation").unwrap_or(0);
        s.active = !super::nib::coder_bool(c, "NSDeactivated").unwrap_or(false);
        (s.first, s.second)
    } else {
        (0, 0)
    };
    register_constraint_ref(first, this);
    register_constraint_ref(second, this);
    this
}
unsafe extern "C" fn lc_activate(_: u64, _: u64, arr: u64) {
    if arr == 0 { return; }
    let n = unsafe { objc::msg_send(arr, "count", &[]) };
    for i in 0..n {
        let c = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) };
        unsafe { lc_set_active(c, 0, 1) };
    }
}
unsafe extern "C" fn lc_deactivate(_: u64, _: u64, arr: u64) {
    if arr == 0 { return; }
    let n = unsafe { objc::msg_send(arr, "count", &[]) };
    for i in 0..n {
        let c = unsafe { objc::msg_send(arr, "objectAtIndex:", &[i]) };
        unsafe { lc_set_active(c, 0, 0) };
    }
}
unsafe extern "C" fn lc_make(cls: u64, _: u64, first: u64, fa: i64, rel: i64, second: u64, sa: i64, mult: f64, constant: f64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "new", &[]) };
    if let Some(s) = lcs(o) {
        s.first = first;
        s.first_attr = fa;
        s.relation = rel;
        s.second = second;
        s.second_attr = sa;
        s.multiplier = mult;
        s.constant = constant;
    }
    register_constraint_ref(first, o);
    register_constraint_ref(second, o);
    objc::push_autorelease(o)
}

/// Visual Format Language (`H:|[a(100)]-8-[b]|`, `V:|-12-[v]-12-|`).
unsafe extern "C" fn lc_vfl(_: u64, _: u64, fmt_obj: u64, _opts: u64, metrics: u64, views: u64) -> u64 {
    let fmt = text(fmt_obj);
    if fmt.is_empty() || views == 0 {
        return empty_array();
    }
    let (vertical, body) = if let Some(r) = fmt.strip_prefix("V:") {
        (true, r)
    } else if let Some(r) = fmt.strip_prefix("H:") {
        (false, r)
    } else {
        (false, fmt.as_str())
    };
    let (lead_attr, trail_attr, size_attr) = if vertical { (3, 4, 8) } else { (5, 6, 7) };
    let lookup_metric = |tok: &str| -> Option<f64> {
        if let Ok(v) = tok.trim().parse::<f64>() {
            return Some(v);
        }
        if metrics != 0 {
            let num = unsafe { objc::msg_send(metrics, "objectForKey:", &[ns(tok.trim())]) };
            if num != 0 {
                return Some(unsafe { get_f(num, "doubleValue") });
            }
        }
        None
    };
    let lookup_view = |name: &str| -> u64 {
        unsafe { objc::msg_send(views, "objectForKey:", &[ns(name.trim())]) }
    };
    let mut out = Vec::new();
    let bytes = body.as_bytes();
    let mut i = 0usize;
    let mut prev_item: Option<u64> = None; // Some(0) = superview '|', Some(v) = view
    let mut pending_space: Option<f64> = None;
    while i < bytes.len() {
        match bytes[i] {
            b'|' => {
                if let Some(prev) = prev_item {
                    if prev != 0 {
                        let sup = superview(prev);
                        if sup != 0 {
                            let sp = pending_space.unwrap_or(0.0);
                            out.push(new_constraint(sup, trail_attr, 0, prev, trail_attr, 1.0, sp));
                        }
                    }
                }
                prev_item = Some(0);
                pending_space = None;
                i += 1;
            }
            b'-' => {
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i] != b'-' && bytes[i] != b'[' && bytes[i] != b'|' {
                    i += 1;
                }
                let tok = body[start..i].trim().trim_start_matches('(').trim_end_matches(')');
                let tok = tok.strip_prefix("==").unwrap_or(tok);
                pending_space = if tok.is_empty() { Some(8.0) } else { lookup_metric(tok).or(Some(8.0)) };
                if i < bytes.len() && bytes[i] == b'-' {
                    i += 1;
                }
            }
            b'[' => {
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i] != b']' {
                    i += 1;
                }
                let spec = &body[start..i];
                if i < bytes.len() { i += 1; }
                let (vname, preds) = match spec.find('(') {
                    Some(p) => (&spec[..p], Some(spec[p + 1..].trim_end_matches(')'))),
                    None => (spec, None),
                };
                let v = lookup_view(vname);
                if v != 0 {
                    if let Some(pred_list) = preds {
                        for pred in pred_list.split(',') {
                            let p = pred.trim();
                            let (rel, rest) = if let Some(r) = p.strip_prefix(">=") {
                                (1, r)
                            } else if let Some(r) = p.strip_prefix("<=") {
                                (-1, r)
                            } else if let Some(r) = p.strip_prefix("==") {
                                (0, r)
                            } else {
                                (0, p)
                            };
                            let rest = rest.split('@').next().unwrap_or(rest).trim();
                            if let Some(val) = lookup_metric(rest) {
                                out.push(new_constraint(v, size_attr, rel, 0, 0, 1.0, val));
                            } else {
                                let ov = lookup_view(rest);
                                if ov != 0 {
                                    out.push(new_constraint(v, size_attr, rel, ov, size_attr, 1.0, 0.0));
                                }
                            }
                        }
                    }
                    if let Some(prev) = prev_item {
                        let sp = pending_space.unwrap_or(0.0);
                        if prev == 0 {
                            let sup = superview(v);
                            if sup != 0 {
                                out.push(new_constraint(v, lead_attr, 0, sup, lead_attr, 1.0, sp));
                            }
                        } else {
                            out.push(new_constraint(v, lead_attr, 0, prev, trail_attr, 1.0, sp));
                        }
                    }
                    prev_item = Some(v);
                }
                pending_space = None;
            }
            _ => {
                i += 1;
            }
        }
    }
    array_of(&out)
}

unsafe extern "C" fn lc_active(this: u64, _: u64) -> u64 { yes(lcs(this).map(|s| s.active).unwrap_or(false)) }
unsafe extern "C" fn lc_set_active(this: u64, _: u64, b: u8) {
    let on = b != 0;
    let Some((first, second)) = lcs(this).map(|s| {
        s.active = on;
        (s.first, s.second)
    }) else {
        return;
    };
    let v1 = resolve_item_view(first).0;
    let v2 = resolve_item_view(second).0;
    let host = common_ancestor(v1, v2);
    if on {
        register_constraint_ref(first, this);
        register_constraint_ref(second, this);
        if host != 0 {
            let already = vs(host).map(|v| v.constraints.contains(&this)).unwrap_or(false);
            if !already {
                retain_obj(this);
                if let Some(v) = vs(host) {
                    v.constraints.push(this);
                    v.needs_layout = true;
                }
            }
        }
    } else if host != 0 {
        let had = vs(host).map(|v| v.constraints.contains(&this)).unwrap_or(false);
        if let Some(v) = vs(host) {
            v.constraints.retain(|x| *x != this);
            v.needs_layout = true;
        }
        if had {
            release_obj(this);
        }
    }
    mark_constraint_dirty(this);
}
unsafe extern "C" fn lc_const(this: u64, _: u64) -> f64 { lcs(this).map(|s| s.constant).unwrap_or(0.0) }
unsafe extern "C" fn lc_set_const(this: u64, _: u64, v: f64) {
    if let Some(s) = lcs(this) { s.constant = v; }
    mark_constraint_dirty(this);
}
unsafe extern "C" fn lc_prio(this: u64, _: u64) -> f32 { lcs(this).map(|s| s.priority).unwrap_or(1000.0) }
unsafe extern "C" fn lc_set_prio(this: u64, _: u64, v: f32) {
    if let Some(s) = lcs(this) { s.priority = v; }
    mark_constraint_dirty(this);
}
unsafe extern "C" fn lc_mult(this: u64, _: u64) -> f64 { lcs(this).map(|s| s.multiplier).unwrap_or(1.0) }
unsafe extern "C" fn lc_first(this: u64, _: u64) -> u64 { lcs(this).map(|s| s.first).unwrap_or(0) }
unsafe extern "C" fn lc_second(this: u64, _: u64) -> u64 { lcs(this).map(|s| s.second).unwrap_or(0) }
unsafe extern "C" fn lc_first_attr(this: u64, _: u64) -> i64 { lcs(this).map(|s| s.first_attr).unwrap_or(0) }
unsafe extern "C" fn lc_second_attr(this: u64, _: u64) -> i64 { lcs(this).map(|s| s.second_attr).unwrap_or(0) }
unsafe extern "C" fn lc_relation(this: u64, _: u64) -> i64 { lcs(this).map(|s| s.relation).unwrap_or(0) }
unsafe extern "C" fn lc_ident(this: u64, _: u64) -> u64 { lcs(this).map(|s| s.ident).unwrap_or(0) }
unsafe extern "C" fn lc_set_ident(this: u64, _: u64, id: u64) { retain_obj(id); if let Some(s) = lcs(this) { s.ident = id; } }

fn make_from_anchors(a1: u64, rel: i64, a2: u64, mult: f64, c: f64) -> u64 {
    let (i1, at1) = ans(a1).map(|a| (a.item, a.attr)).unwrap_or((0, 0));
    let (i2, at2) = if a2 != 0 { ans(a2).map(|a| (a.item, a.attr)).unwrap_or((0, 0)) } else { (0, 0) };
    new_constraint(i1, at1, rel, i2, at2, mult, c)
}

unsafe extern "C" fn la_eq(this: u64, _: u64, other: u64) -> u64 { make_from_anchors(this, 0, other, 1.0, 0.0) }
unsafe extern "C" fn la_eq_c(this: u64, _: u64, other: u64, c: f64) -> u64 { make_from_anchors(this, 0, other, 1.0, c) }
unsafe extern "C" fn la_ge(this: u64, _: u64, other: u64) -> u64 { make_from_anchors(this, 1, other, 1.0, 0.0) }
unsafe extern "C" fn la_ge_c(this: u64, _: u64, other: u64, c: f64) -> u64 { make_from_anchors(this, 1, other, 1.0, c) }
unsafe extern "C" fn la_le(this: u64, _: u64, other: u64) -> u64 { make_from_anchors(this, -1, other, 1.0, 0.0) }
unsafe extern "C" fn la_le_c(this: u64, _: u64, other: u64, c: f64) -> u64 { make_from_anchors(this, -1, other, 1.0, c) }

unsafe extern "C" fn la_sys_eq(this: u64, _: u64, other: u64, m: f64) -> u64 { make_from_anchors(this, 0, other, 1.0, 8.0 * m) }
unsafe extern "C" fn la_sys_ge(this: u64, _: u64, other: u64, m: f64) -> u64 { make_from_anchors(this, 1, other, 1.0, 8.0 * m) }
unsafe extern "C" fn la_sys_le(this: u64, _: u64, other: u64, m: f64) -> u64 { make_from_anchors(this, -1, other, 1.0, 8.0 * m) }

unsafe extern "C" fn la_dim_eq_c(this: u64, _: u64, c: f64) -> u64 { make_from_anchors(this, 0, 0, 1.0, c) }
unsafe extern "C" fn la_dim_ge_c(this: u64, _: u64, c: f64) -> u64 { make_from_anchors(this, 1, 0, 1.0, c) }
unsafe extern "C" fn la_dim_le_c(this: u64, _: u64, c: f64) -> u64 { make_from_anchors(this, -1, 0, 1.0, c) }
unsafe extern "C" fn la_eq_m(this: u64, _: u64, other: u64, m: f64) -> u64 { make_from_anchors(this, 0, other, m, 0.0) }
unsafe extern "C" fn la_eq_mc(this: u64, _: u64, other: u64, m: f64, c: f64) -> u64 { make_from_anchors(this, 0, other, m, c) }
unsafe extern "C" fn la_ge_m(this: u64, _: u64, other: u64, m: f64) -> u64 { make_from_anchors(this, 1, other, m, 0.0) }
unsafe extern "C" fn la_ge_mc(this: u64, _: u64, other: u64, m: f64, c: f64) -> u64 { make_from_anchors(this, 1, other, m, c) }
unsafe extern "C" fn la_le_m(this: u64, _: u64, other: u64, m: f64) -> u64 { make_from_anchors(this, -1, other, m, 0.0) }
unsafe extern "C" fn la_le_mc(this: u64, _: u64, other: u64, m: f64, c: f64) -> u64 { make_from_anchors(this, -1, other, m, c) }

// ---------------------------------------------------------------------------
// Auto Layout constraint solver

/// Resolves an item (`NSView` or `NSLayoutGuide`) to `(view_ptr, margin_inset)`.
fn resolve_item_view(item: u64) -> (u64, f64) {
    if item == 0 {
        return (0, 0.0);
    }
    if let Some(gs) = st_get::<LayoutGuideState>(item) {
        return (gs.owning_view, if gs.is_margins { 8.0 } else { 0.0 });
    }
    if is_view(item) {
        return (item, 0.0);
    }
    (0, 0.0)
}

/// Returns cross-axis `(leading_inset, trailing_inset, fixed_span)` from active constraints
/// between `stack` (`NSStackView`) and an arranged `child` (`orient == 1`: X-axis; `orient == 0`: Y-axis).
pub fn stack_cross_insets(stack: u64, child: u64, orient: i64) -> (Option<f64>, Option<f64>, Option<f64>) {
    let mut lead = None;
    let mut trail = None;
    let mut span = None;
    let (a_lead1, a_lead2, a_trail1, a_trail2, a_span) = if orient == 1 {
        (1, 5, 2, 6, 7)
    } else {
        (3, 3, 4, 4, 8)
    };
    let mut cands = vs(stack).map(|v| v.constraints.clone()).unwrap_or_default();
    if let Some(cv) = vs(child) {
        for &c in &cv.constraints {
            if !cands.contains(&c) { cands.push(c); }
        }
        for &c in &cv.ref_constraints {
            if !cands.contains(&c) { cands.push(c); }
        }
    }
    for c in cands {
        let Some(st) = lcs(c).map(|s| s.clone()) else { continue };
        if !st.active || st.relation != 0 {
            continue;
        }
        let v1 = resolve_item_view(st.first).0;
        let v2 = resolve_item_view(st.second).0;
        if v1 == child && v2 == 0 && st.first_attr == a_span {
            span = Some(st.constant);
        } else if v1 == child && v2 == stack && (st.first_attr == a_lead1 || st.first_attr == a_lead2) && (st.second_attr == a_lead1 || st.second_attr == a_lead2) {
            lead = Some(st.constant);
        } else if v1 == stack && v2 == child && (st.first_attr == a_lead1 || st.first_attr == a_lead2) && (st.second_attr == a_lead1 || st.second_attr == a_lead2) {
            lead = Some(-st.constant);
        } else if v1 == stack && v2 == child && (st.first_attr == a_trail1 || st.first_attr == a_trail2) && (st.second_attr == a_trail1 || st.second_attr == a_trail2) {
            trail = Some(st.constant);
        } else if v1 == child && v2 == stack && (st.first_attr == a_trail1 || st.first_attr == a_trail2) && (st.second_attr == a_trail1 || st.second_attr == a_trail2) {
            trail = Some(-st.constant);
        }
    }
    (lead, trail, span)
}

fn is_custom_layout_owner(v: u64) -> bool {
    is_kind(v, "NSSplitView")
        || is_kind(v, "NSStackView")
        || is_kind(v, "NSScrollView")
        || is_kind(v, "NSClipView")
        || is_kind(v, "NSTableView")
        || is_kind(v, "NSCollectionView")
}

#[derive(Clone, Copy)]
struct LinTerm {
    var: usize,
    coeff: f64,
}

#[derive(Clone)]
struct LinEq {
    terms: [LinTerm; 4],
    nterms: usize,
    bias: f64,     // sum(coeff * var) + bias [rel] 0
    relation: i64, // -1 <=, 0 ==, 1 >=
    priority: f32,
}

fn append_attr_terms(
    node_idx: usize,
    is_free: bool,
    fixed_box: [f64; 4], // [L, R, T, B]
    attr: i64,
    guide_margin: f64,
    scale: f64,
    terms: &mut [LinTerm; 4],
    nterms: &mut usize,
    bias: &mut f64,
) -> bool {
    // Express attribute in top-down coordinates: c_l*L + c_r*R + c_t*T + c_b*B + c0
    let (cl, cr, ct, cb, c0) = match attr {
        1 | 5 => (1.0, 0.0, 0.0, 0.0, guide_margin),
        13 | 17 => (1.0, 0.0, 0.0, 0.0, guide_margin.max(8.0)),
        2 | 6 => (0.0, 1.0, 0.0, 0.0, -guide_margin),
        14 | 18 => (0.0, 1.0, 0.0, 0.0, -guide_margin.max(8.0)),
        3 => (0.0, 0.0, 1.0, 0.0, guide_margin),
        15 => (0.0, 0.0, 1.0, 0.0, guide_margin.max(8.0)),
        4 | 11 => (0.0, 0.0, 0.0, 1.0, -guide_margin),
        16 => (0.0, 0.0, 0.0, 1.0, -guide_margin.max(8.0)),
        12 => (0.0, 0.0, 0.25, 0.75, 0.0),
        7 => (-1.0, 1.0, 0.0, 0.0, -2.0 * guide_margin),
        8 => (0.0, 0.0, -1.0, 1.0, -2.0 * guide_margin),
        9 | 19 => (0.5, 0.5, 0.0, 0.0, 0.0),
        10 | 20 => (0.0, 0.0, 0.5, 0.5, 0.0),
        _ => return false,
    };
    *bias += scale * c0;
    let coeffs = [cl * scale, cr * scale, ct * scale, cb * scale];
    if !is_free {
        for k in 0..4 {
            *bias += coeffs[k] * fixed_box[k];
        }
        return true;
    }
    for (k, &c) in coeffs.iter().enumerate() {
        if c.abs() < 1e-9 {
            continue;
        }
        let v_id = node_idx * 4 + k;
        if let Some(pos) = (0..*nterms).find(|&p| terms[p].var == v_id) {
            terms[pos].coeff += c;
        } else if *nterms < 4 {
            terms[*nterms] = LinTerm { var: v_id, coeff: c };
            *nterms += 1;
        }
    }
    true
}

fn solve_auto_layout_cluster(root: u64) {
    if root == 0 || is_custom_layout_owner(root) {
        return;
    }
    let Some(root_vs) = get(root) else { return };
    if root_vs.subviews.is_empty() {
        return;
    }
    let root_b = root_vs.bounds;
    if root_b.size.width <= 0.0 && root_b.size.height <= 0.0 {
        return;
    }

    // Collect connected Auto Layout cluster rooted at `root`.
    // Index 0 is `root` (fixed). Direct subviews are included; we recurse into plain
    // `!translates` NSView containers (e.g. `StatusStackView` -> `NSStackView`) so
    // child intrinsic sizes propagate through edge-pinned wrapper views in one pass.
    struct Node {
        view: u64,
        parent_idx: usize,
        free: bool,
        box_td: [f64; 4], // [L, R, T, B] in root top-down space
        init_sz: (f64, f64),
    }
    let mut nodes: Vec<Node> = vec![Node {
        view: root,
        parent_idx: 0,
        free: false,
        box_td: [0.0, root_b.size.width.max(0.0), 0.0, root_b.size.height.max(0.0)],
        init_sz: (root_b.size.width, root_b.size.height),
    }];
    let mut idx_map: std::collections::HashMap<u64, usize> = std::collections::HashMap::new();
    idx_map.insert(root, 0);

    let mut queue = vec![0usize];
    let mut q_head = 0usize;
    let mut any_free = false;
    while q_head < queue.len() && nodes.len() < 256 {
        let pidx = queue[q_head];
        q_head += 1;
        let pview = nodes[pidx].view;
        let pbox = nodes[pidx].box_td;
        let ph = (pbox[3] - pbox[2]).max(0.0);
        let p_flipped = flipped(pview);
        for s in subviews(pview) {
            if idx_map.contains_key(&s) {
                continue;
            }
            let Some(sv) = get(s) else { continue };
            let has_active_ref = sv.ref_constraints.iter().chain(sv.constraints.iter()).any(|&c| {
                lcs(c).map(|cs| cs.active).unwrap_or(false)
            });
            let free = !sv.translates || (sv.frame.size.width == 0.0 && sv.frame.size.height == 0.0 && has_active_ref);
            if free {
                any_free = true;
            }
            let f = sv.frame;
            let ly_top = if p_flipped { f.origin.y } else { ph - f.origin.y - f.size.height };
            let l = pbox[0] + f.origin.x;
            let t = pbox[2] + ly_top;
            let r = l + f.size.width.max(0.0);
            let b = t + f.size.height.max(0.0);
            let nidx = nodes.len();
            idx_map.insert(s, nidx);
            nodes.push(Node {
                view: s,
                parent_idx: pidx,
                free,
                box_td: [l, r, t, b],
                init_sz: (f.size.width, f.size.height),
            });
            if free && !is_custom_layout_owner(s) && !is_kind(s, "NSControl") {
                queue.push(nidx);
            }
        }
    }
    if !any_free {
        return;
    }

    // Gather all active constraints touching nodes in this cluster.
    let mut seen_c: Vec<u64> = Vec::new();
    for n in &nodes {
        if let Some(v) = vs(n.view) {
            for &c in v.constraints.iter().chain(v.ref_constraints.iter()) {
                if !seen_c.contains(&c) {
                    seen_c.push(c);
                }
            }
        }
    }

    let mut hard_eqs: Vec<LinEq> = Vec::new();
    let mut soft_eqs: Vec<LinEq> = Vec::new();
    for c in seen_c {
        let Some(st) = lcs(c).map(|s| s.clone()) else { continue };
        if !st.active || st.first == 0 || st.first_attr == 0 {
            continue;
        }
        let (v1, m1) = resolve_item_view(st.first);
        let Some(&idx1) = idx_map.get(&v1) else { continue };
        let (idx2_opt, m2) = if st.second != 0 && st.second_attr != 0 {
            let (v2, m2) = resolve_item_view(st.second);
            let Some(&idx2) = idx_map.get(&v2) else { continue };
            (Some(idx2), m2)
        } else {
            (None, 0.0)
        };
        if !nodes[idx1].free && idx2_opt.map(|i| !nodes[i].free).unwrap_or(true) {
            continue;
        }
        let mut terms = [LinTerm { var: 0, coeff: 0.0 }; 4];
        let mut nterms = 0usize;
        let mut bias = -st.constant;
        if !append_attr_terms(idx1, nodes[idx1].free, nodes[idx1].box_td, st.first_attr, m1, 1.0, &mut terms, &mut nterms, &mut bias) {
            continue;
        }
        if let Some(idx2) = idx2_opt {
            if !append_attr_terms(idx2, nodes[idx2].free, nodes[idx2].box_td, st.second_attr, m2, -st.multiplier, &mut terms, &mut nterms, &mut bias) {
                continue;
            }
        }
        if nterms == 0 {
            continue;
        }
        let eq = LinEq { terms, nterms, bias, relation: st.relation, priority: st.priority };
        if st.priority >= 999.0 {
            hard_eqs.push(eq);
        } else {
            soft_eqs.push(eq);
        }
    }

    if hard_eqs.is_empty() && soft_eqs.is_empty() {
        return;
    }

    // Add intrinsic content size & fallback initial size soft equations for free nodes.
    for (idx, n) in nodes.iter_mut().enumerate() {
        if !n.free {
            continue;
        }
        let intr = unsafe { get_s(n.view, "intrinsicContentSize") };
        let (hug_h, hug_v, cr_h, cr_v) = get(n.view)
            .map(|v| (v.hugging[0], v.hugging[1], v.comp_res[0], v.comp_res[1]))
            .unwrap_or((250.0, 250.0, 750.0, 750.0));
        if intr.width >= 0.0 {
            if (n.box_td[1] - n.box_td[0]) <= 0.0 {
                n.box_td[1] = n.box_td[0] + intr.width;
            }
            // Content hugging (<= intr.width) & compression resistance (>= intr.width)
            soft_eqs.push(LinEq {
                terms: [LinTerm { var: idx * 4, coeff: -1.0 }, LinTerm { var: idx * 4 + 1, coeff: 1.0 }, LinTerm { var: 0, coeff: 0.0 }, LinTerm { var: 0, coeff: 0.0 }],
                nterms: 2,
                bias: -intr.width,
                relation: -1,
                priority: hug_h,
            });
            soft_eqs.push(LinEq {
                terms: [LinTerm { var: idx * 4, coeff: -1.0 }, LinTerm { var: idx * 4 + 1, coeff: 1.0 }, LinTerm { var: 0, coeff: 0.0 }, LinTerm { var: 0, coeff: 0.0 }],
                nterms: 2,
                bias: -intr.width,
                relation: 1,
                priority: cr_h,
            });
        } else if n.init_sz.0 > 0.0 && !is_custom_layout_owner(n.view) && subviews(n.view).is_empty() {
            soft_eqs.push(LinEq {
                terms: [LinTerm { var: idx * 4, coeff: -1.0 }, LinTerm { var: idx * 4 + 1, coeff: 1.0 }, LinTerm { var: 0, coeff: 0.0 }, LinTerm { var: 0, coeff: 0.0 }],
                nterms: 2,
                bias: -n.init_sz.0,
                relation: 0,
                priority: 40.0,
            });
        }
        if intr.height >= 0.0 {
            if (n.box_td[3] - n.box_td[2]) <= 0.0 {
                n.box_td[3] = n.box_td[2] + intr.height;
            }
            soft_eqs.push(LinEq {
                terms: [LinTerm { var: idx * 4 + 2, coeff: -1.0 }, LinTerm { var: idx * 4 + 3, coeff: 1.0 }, LinTerm { var: 0, coeff: 0.0 }, LinTerm { var: 0, coeff: 0.0 }],
                nterms: 2,
                bias: -intr.height,
                relation: -1,
                priority: hug_v,
            });
            soft_eqs.push(LinEq {
                terms: [LinTerm { var: idx * 4 + 2, coeff: -1.0 }, LinTerm { var: idx * 4 + 3, coeff: 1.0 }, LinTerm { var: 0, coeff: 0.0 }, LinTerm { var: 0, coeff: 0.0 }],
                nterms: 2,
                bias: -intr.height,
                relation: 1,
                priority: cr_v,
            });
        } else if n.init_sz.1 > 0.0 && !is_custom_layout_owner(n.view) && subviews(n.view).is_empty() {
            soft_eqs.push(LinEq {
                terms: [LinTerm { var: idx * 4 + 2, coeff: -1.0 }, LinTerm { var: idx * 4 + 3, coeff: 1.0 }, LinTerm { var: 0, coeff: 0.0 }, LinTerm { var: 0, coeff: 0.0 }],
                nterms: 2,
                bias: -n.init_sz.1,
                relation: 0,
                priority: 40.0,
            });
        }
    }

    // Sort soft equations ascending by priority so higher-priority soft equations project after lower ones,
    // and required (hard) equations project last in every sweep.
    soft_eqs.sort_by(|a, b| a.priority.partial_cmp(&b.priority).unwrap_or(std::cmp::Ordering::Equal));

    let mut vars = vec![0.0_f64; nodes.len() * 4];
    for (i, n) in nodes.iter().enumerate() {
        vars[i * 4..i * 4 + 4].copy_from_slice(&n.box_td);
    }

    let project_eq = |eq: &LinEq, vars: &mut [f64], omega: f64| -> f64 {
        let mut val = eq.bias;
        let mut norm2 = 0.0;
        for t in &eq.terms[..eq.nterms] {
            val += t.coeff * vars[t.var];
            norm2 += t.coeff * t.coeff;
        }
        if norm2 < 1e-12 {
            return 0.0;
        }
        let violated = match eq.relation {
            0 => val.abs() > 1e-4,
            1 => val < -1e-4,
            -1 => val > 1e-4,
            _ => false,
        };
        if !violated {
            return 0.0;
        }
        let step = -omega * val / norm2;
        for t in &eq.terms[..eq.nterms] {
            vars[t.var] += step * t.coeff;
        }
        val.abs()
    };

    for _ in 0..48 {
        let mut max_err = 0.0_f64;
        for eq in &soft_eqs {
            let w = if eq.priority >= 500.0 { 1.0 } else if eq.priority >= 200.0 { 0.85 } else { 0.25 };
            let _ = project_eq(eq, &mut vars, w);
        }
        for _ in 0..3 {
            for eq in &hard_eqs {
                max_err = max_err.max(project_eq(eq, &mut vars, 1.0));
            }
            for i in 1..nodes.len() {
                if nodes[i].free {
                    if vars[i * 4 + 1] < vars[i * 4] {
                        let mid = 0.5 * (vars[i * 4] + vars[i * 4 + 1]);
                        vars[i * 4] = mid;
                        vars[i * 4 + 1] = mid;
                    }
                    if vars[i * 4 + 3] < vars[i * 4 + 2] {
                        let mid = 0.5 * (vars[i * 4 + 2] + vars[i * 4 + 3]);
                        vars[i * 4 + 2] = mid;
                        vars[i * 4 + 3] = mid;
                    }
                }
            }
        }
        if max_err < 1e-3 && soft_eqs.is_empty() {
            break;
        }
    }

    // Write solved frames back in topological order (parents before children).
    let snap = |v: f64| (v * 100.0).round() / 100.0;
    IN_SOLVER.with(|c| c.set(true));
    for i in 1..nodes.len() {
        if !nodes[i].free {
            continue;
        }
        let pidx = nodes[i].parent_idx;
        let pl = vars[pidx * 4];
        let pt = vars[pidx * 4 + 2];
        let pb = vars[pidx * 4 + 3];
        let ph = (pb - pt).max(0.0);

        let l = vars[i * 4];
        let r = vars[i * 4 + 1].max(l);
        let t = vars[i * 4 + 2];
        let b = vars[i * 4 + 3].max(t);

        let w = snap(r - l);
        let h = snap(b - t);
        let lx = snap(l - pl);
        let ly_top = snap(t - pt);
        let p_flipped = flipped(nodes[pidx].view);
        let ly = if p_flipped { ly_top } else { snap(ph - ly_top - h) };
        let new_f = rect(lx, ly, w, h);
        let old_f = frame(nodes[i].view);
        if (new_f.origin.x - old_f.origin.x).abs() > 0.05
            || (new_f.origin.y - old_f.origin.y).abs() > 0.05
            || (new_f.size.width - old_f.size.width).abs() > 0.05
            || (new_f.size.height - old_f.size.height).abs() > 0.05
        {
            unsafe { send_r(nodes[i].view, "setFrame:", new_f) };
            if let Some(sv) = vs(nodes[i].view) {
                sv.needs_layout = true;
            }
        }
    }
    IN_SOLVER.with(|c| c.set(false));
}
unsafe extern "C" fn v_add_track(this: u64, _: u64, area: u64) {
    if area == 0 {
        return;
    }
    retain_obj(area);
    if let Some(t) = track(area) {
        t.view = this;
    }
    if let Some(v) = vs(this) {
        v.tracking.push(area);
    }
}
unsafe extern "C" fn v_rm_track(this: u64, _: u64, area: u64) {
    let had = vs(this).map(|v| v.tracking.contains(&area)).unwrap_or(false);
    if let Some(v) = vs(this) {
        v.tracking.retain(|a| *a != area);
    }
    if had {
        release_obj(area);
    }
}
unsafe extern "C" fn v_tracks(this: u64, _: u64) -> u64 { array_of(&vs(this).map(|v| v.tracking.clone()).unwrap_or_default()) }
unsafe extern "C" fn v_add_track_rect(this: u64, _: u64, r: NSRect, owner: u64, user: u64, inside: u64) -> i64 {
    let area = unsafe { objc::msg_send(class("NSTrackingArea"), "alloc", &[]) };
    if let Some(t) = track(area) {
        *t = TrackState { rect: r, options: 0x01 | 0x80, owner, user, view: this, inside: inside != 0 };
    }
    if let Some(v) = vs(this) {
        v.tracking.push(area);
    }
    area as i64
}
unsafe extern "C" fn v_cursor(this: u64, _: u64, r: NSRect, cursor: u64) {
    if let Some(v) = vs(this) { v.cursor_rects.push((r, cursor)); }
}
unsafe extern "C" fn v_discard_cursors(this: u64, _: u64) {
    if let Some(v) = vs(this) { v.cursor_rects.clear(); }
}
unsafe extern "C" fn v_mask(this: u64, _: u64, m: u64) {
    if let Some(v) = vs(this) { v.autoresizing = m; }
}
unsafe extern "C" fn v_mask_get(this: u64, _: u64) -> u64 { vs(this).map(|v| v.autoresizing).unwrap_or(0) }
unsafe extern "C" fn v_auto(this: u64, _: u64, f: u64) {
    if let Some(v) = vs(this) { v.autoresizes = f != 0; }
}
unsafe extern "C" fn v_auto_get(this: u64, _: u64) -> u64 { yes(vs(this).map(|v| v.autoresizes).unwrap_or(true)) }
unsafe extern "C" fn v_resize_subs(this: u64, _: u64, old: NSSize) {
    for s in subviews(this) {
        unsafe { send_s(s, "resizeWithOldSuperviewSize:", old) };
    }
}
/// Springs and struts.
unsafe extern "C" fn v_resize_with(this: u64, _: u64, old: NSSize) {
    let parent = superview(this);
    let Some(v) = get(this) else { return };
    if parent == 0 {
        return;
    }
    let mut mask = v.autoresizing;
    let new = bounds(parent).size;
    let mut f = v.frame;
    if mask == 0 {
        let has_active_constraints = v.constraints.iter().chain(v.ref_constraints.iter()).any(|&c| {
            lcs(c).map(|cs| cs.active).unwrap_or(false)
        });
        if has_active_constraints {
            if let Some(pv) = vs(parent) {
                pv.needs_layout = true;
            }
            return;
        }
        let fills_old = old.width > 0.0
            && old.height > 0.0
            && f.origin.x.abs() < 2.0
            && f.origin.y.abs() < 2.0
            && (f.size.width - old.width).abs() < 2.0
            && (f.size.height - old.height).abs() < 2.0;
        if fills_old {
            mask = 2 | 16; // NSViewWidthSizable | NSViewHeightSizable
        } else {
            return;
        }
    }
    let dist = |delta: f64, flex: [bool; 3], vals: [f64; 3]| -> [f64; 3] {
        let total: f64 = (0..3).filter(|i| flex[*i]).map(|i| vals[i].max(0.0)).sum();
        let n = flex.iter().filter(|x| **x).count() as f64;
        let mut out = [0.0; 3];
        if n == 0.0 {
            return out;
        }
        for i in 0..3 {
            if flex[i] {
                out[i] = if total > 0.0 { delta * vals[i].max(0.0) / total } else { delta / n };
            }
        }
        out
    };
    let dx = new.width - old.width;
    if dx != 0.0 {
        let right = old.width - f.origin.x - f.size.width;
        let d = dist(dx, [mask & 1 != 0, mask & 2 != 0, mask & 4 != 0], [f.origin.x, f.size.width, right]);
        f.origin.x += d[0];
        f.size.width = (f.size.width + d[1]).max(0.0);
    }
    let dy = new.height - old.height;
    if dy != 0.0 {
        let top = old.height - f.origin.y - f.size.height;
        let d = dist(dy, [mask & 8 != 0, mask & 16 != 0, mask & 32 != 0], [f.origin.y, f.size.height, top]);
        f.origin.y += d[0];
        f.size.height = (f.size.height + d[1]).max(0.0);
    }
    unsafe { send_r(this, "setFrame:", f) };
}
unsafe extern "C" fn v_set_translates(this: u64, _: u64, f: u64) {
    if let Some(v) = vs(this) { v.translates = f != 0; }
}
unsafe extern "C" fn v_translates(this: u64, _: u64) -> u64 { yes(vs(this).map(|v| v.translates).unwrap_or(true)) }
unsafe extern "C" fn v_set_posts(this: u64, _: u64, f: u64) {
    if let Some(v) = vs(this) { v.post_frame = f != 0; }
}
unsafe extern "C" fn v_posts(this: u64, _: u64) -> u64 { yes(vs(this).map(|v| v.post_frame).unwrap_or(true)) }
unsafe extern "C" fn v_tag(this: u64, _: u64) -> i64 { vs(this).map(|v| v.tag).unwrap_or(-1) }
unsafe extern "C" fn v_set_tag(this: u64, _: u64, t: i64) {
    if let Some(v) = vs(this) { v.tag = t; }
}
unsafe extern "C" fn v_with_tag(this: u64, _: u64, tag: i64) -> u64 {
    fn walk(v: u64, tag: i64) -> u64 {
        if unsafe { objc::msg_send(v, "tag", &[]) } as i64 == tag {
            return v;
        }
        for s in subviews(v) {
            let h = walk(s, tag);
            if h != 0 {
                return h;
            }
        }
        0
    }
    walk(this, tag)
}
unsafe extern "C" fn v_tip(this: u64, _: u64, t: u64) {
    let t = if t != 0 { unsafe { objc::msg_send(t, "copy", &[]) } } else { 0 };
    if let Some(v) = vs(this) {
        let old = v.tooltip;
        v.tooltip = t;
        release_obj(old);
    }
}
unsafe extern "C" fn v_tip_get(this: u64, _: u64) -> u64 { vs(this).map(|v| v.tooltip).unwrap_or(0) }
static VIEW_TOOLTIP_RECTS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, Vec<(i64, NSRect, u64, u64)>>>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashMap::new()));
static NEXT_TOOLTIP_TAG: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1);
unsafe extern "C" fn v_remove_all_tips(this: u64, _: u64) {
    VIEW_TOOLTIP_RECTS.lock().unwrap_or_else(|e| e.into_inner()).remove(&this);
    if let Some(v) = vs(this) {
        let old = v.tooltip;
        v.tooltip = 0;
        release_obj(old);
    }
}
unsafe extern "C" fn v_add_tip_rect(this: u64, _: u64, r: NSRect, owner: u64, user_data: u64) -> i64 {
    let tag = NEXT_TOOLTIP_TAG.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    VIEW_TOOLTIP_RECTS.lock().unwrap_or_else(|e| e.into_inner()).entry(this).or_default().push((tag, r, owner, user_data));
    tag
}
unsafe extern "C" fn v_remove_tip(this: u64, _: u64, tag: i64) {
    if let Some(list) = VIEW_TOOLTIP_RECTS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(&this) {
        list.retain(|e| e.0 != tag);
    }
}
unsafe extern "C" fn v_ident(this: u64, _: u64) -> u64 { vs(this).map(|v| v.identifier).unwrap_or(0) }
unsafe extern "C" fn v_set_ident(this: u64, _: u64, t: u64) {
    let t = if t != 0 { unsafe { objc::msg_send(t, "copy", &[]) } } else { 0 };
    if let Some(v) = vs(this) { v.identifier = t; }
}
unsafe extern "C" fn v_conv_from(this: u64, _: u64, p: NSPoint, from: u64) -> NSPoint { convert_point(p, from, this) }
unsafe extern "C" fn v_conv_to(this: u64, _: u64, p: NSPoint, to: u64) -> NSPoint { convert_point(p, this, to) }
unsafe extern "C" fn v_conv_size(_: u64, _: u64, s: NSSize, _: u64) -> NSSize { s }
unsafe extern "C" fn v_conv_rect_from(this: u64, _: u64, r: NSRect, from: u64) -> NSRect { convert_rect(r, from, this) }
unsafe extern "C" fn v_conv_rect_to(this: u64, _: u64, r: NSRect, to: u64) -> NSRect { convert_rect(r, this, to) }
fn scale_for(view: u64) -> f64 {
    let w = window_of(view);
    if w != 0 { super::window::scale_of(w) } else { super::screen::scale_of(0) }
}
unsafe extern "C" fn v_pt_to_backing(this: u64, _: u64, p: NSPoint) -> NSPoint {
    let s = scale_for(this);
    point(p.x * s, p.y * s)
}
unsafe extern "C" fn v_pt_from_backing(this: u64, _: u64, p: NSPoint) -> NSPoint {
    let s = scale_for(this);
    point(p.x / s, p.y / s)
}
unsafe extern "C" fn v_size_to_backing(this: u64, _: u64, p: NSSize) -> NSSize {
    let s = scale_for(this);
    size(p.width * s, p.height * s)
}
unsafe extern "C" fn v_size_from_backing(this: u64, _: u64, p: NSSize) -> NSSize {
    let s = scale_for(this);
    size(p.width / s, p.height / s)
}
unsafe extern "C" fn v_rect_to_backing(this: u64, _: u64, r: NSRect) -> NSRect {
    let s = scale_for(this);
    rect(r.origin.x * s, r.origin.y * s, r.size.width * s, r.size.height * s)
}
unsafe extern "C" fn v_rect_from_backing(this: u64, _: u64, r: NSRect) -> NSRect {
    let s = scale_for(this);
    rect(r.origin.x / s, r.origin.y / s, r.size.width / s, r.size.height / s)
}
unsafe extern "C" fn v_identity_p(_: u64, _: u64, p: NSPoint) -> NSPoint { p }
unsafe extern "C" fn v_identity_r(_: u64, _: u64, r: NSRect) -> NSRect { r }
unsafe extern "C" fn v_aligned(this: u64, _: u64, r: NSRect, _opt: u64) -> NSRect {
    let s = scale_for(this);
    let x0 = (r.origin.x * s).round() / s;
    let y0 = (r.origin.y * s).round() / s;
    let x1 = ((r.origin.x + r.size.width) * s).round() / s;
    let y1 = ((r.origin.y + r.size.height) * s).round() / s;
    rect(x0, y0, x1 - x0, y1 - y0)
}
unsafe extern "C" fn v_visible(this: u64, _: u64) -> NSRect {
    if window_of(this) == 0 {
        return zero_rect();
    }
    visible_rect(this)
}
unsafe extern "C" fn v_enclosing_scroll(this: u64, _: u64) -> u64 {
    let sc = class("NSScrollView");
    let mut c = superview(this);
    for _ in 0..256 {
        if c == 0 {
            return 0;
        }
        if sc != 0 && unsafe { objc::msg_send(c, "isKindOfClass:", &[sc]) } != 0 {
            return c;
        }
        c = superview(c);
    }
    0
}
unsafe extern "C" fn v_set_next_key(this: u64, _: u64, n: u64) {
    if let Some(v) = vs(this) { v.next_key = n; }
}
unsafe extern "C" fn v_next_key(this: u64, _: u64) -> u64 { vs(this).map(|v| v.next_key).unwrap_or(0) }
unsafe extern "C" fn v_set_focus(this: u64, _: u64, t: i64) {
    if let Some(v) = vs(this) { v.focus_ring = t; }
}
unsafe extern "C" fn v_focus(this: u64, _: u64) -> i64 { vs(this).map(|v| v.focus_ring).unwrap_or(0) }
unsafe extern "C" fn v_intrinsic(_: u64, _: u64) -> NSSize { size(-1.0, -1.0) }
unsafe extern "C" fn v_fitting_size(this: u64, _: u64) -> NSSize {
    let s = unsafe { get_s(this, "intrinsicContentSize") };
    let f = frame(this).size;
    size(
        if s.width >= 0.0 { s.width } else { f.width.max(0.0) },
        if s.height >= 0.0 { s.height } else { f.height.max(0.0) },
    )
}
unsafe extern "C" fn v_hugging(this: u64, _: u64, orient: i64) -> f32 {
    vs(this).map(|v| v.hugging[usize::from(orient != 0)]).unwrap_or(250.0)
}
unsafe extern "C" fn v_set_hugging(this: u64, _: u64, prio: f32, orient: i64) {
    if let Some(v) = vs(this) {
        v.hugging[usize::from(orient != 0)] = prio;
        v.needs_layout = true;
    }
}
unsafe extern "C" fn v_comp_res(this: u64, _: u64, orient: i64) -> f32 {
    vs(this).map(|v| v.comp_res[usize::from(orient != 0)]).unwrap_or(750.0)
}
unsafe extern "C" fn v_set_comp_res(this: u64, _: u64, prio: f32, orient: i64) {
    if let Some(v) = vs(this) {
        v.comp_res[usize::from(orient != 0)] = prio;
        v.needs_layout = true;
    }
}
unsafe extern "C" fn v_zero_f(_: u64, _: u64) -> f64 { 0.0 }
unsafe extern "C" fn v_fitting(this: u64, _: u64) -> NSSize {
    let s = unsafe { get_s(this, "intrinsicContentSize") };
    if s.width >= 0.0 && s.height >= 0.0 { s } else { frame(this).size }
}
unsafe extern "C" fn v_priority(_: u64, _: u64, _: i64) -> f32 { 250.0 }
unsafe extern "C" fn v_set_appearance(this: u64, _: u64, a: u64) {
    retain_obj(a);
    if let Some(v) = vs(this) { v.appearance = a; }
    super::window::invalidate_view(this);
}
unsafe extern "C" fn v_appearance(this: u64, _: u64) -> u64 { vs(this).map(|v| v.appearance).unwrap_or(0) }
unsafe extern "C" fn v_effective_appearance(this: u64, _: u64) -> u64 {
    let mut c = this;
    for _ in 0..256 {
        if c == 0 {
            break;
        }
        let a = vs(c).map(|v| v.appearance).unwrap_or(0);
        if a != 0 {
            return a;
        }
        c = superview(c);
    }
    let w = window_of(this);
    if w != 0 {
        return unsafe { objc::msg_send(w, "effectiveAppearance", &[]) };
    }
    super::appearance::current()
}
unsafe extern "C" fn v_menu_for_event(this: u64, _: u64, _: u64) -> u64 {
    unsafe { objc::msg_send(this, "menu", &[]) }
}
unsafe extern "C" fn v_bitmap_for_cache(this: u64, _: u64, r: NSRect) -> u64 {
    let s = scale_for(this);
    super::image::new_bitmap_rep((r.size.width * s).ceil().max(1.0) as i64, (r.size.height * s).ceil().max(1.0) as i64, size(r.size.width, r.size.height))
}
unsafe extern "C" fn v_cache_display(this: u64, _: u64, r: NSRect, rep: u64) {
    let ctx = super::image::bitmap_rep_context(rep);
    if ctx.is_null() {
        return;
    }
    let s = scale_for(this);
    unsafe {
        cg::CGContextSaveGState(ctx);
        cg::CGContextScaleCTM(ctx, s, s);
        cg::CGContextTranslateCTM(ctx, -r.origin.x, -r.origin.y);
    }
    let parent = to_super(this).inverse();
    draw_tree(this, ctx, to_super(this).apply_rect(r), parent);
    unsafe { cg::CGContextRestoreGState(ctx) };
}
unsafe extern "C" fn v_input_context(this: u64, _: u64) -> u64 {
    if !responds(this, "insertText:replacementRange:") {
        return 0;
    }
    super::text::input_context_for(this)
}

unsafe extern "C" fn v_in_live_resize(this: u64, _: u64) -> u64 {
    yes(super::window::is_in_live_resize(v_window(this, 0)))
}

unsafe extern "C" fn v_dealloc(this: u64, sel: u64) {
    let subs = subviews(this);
    for s in subs {
        if let Some(sv) = vs(s) {
            sv.superview = 0;
        }
        release_obj(s);
    }
    let (layer, tracks, cstrs, guides, app) = vs(this)
        .map(|v| (v.layer, v.tracking.clone(), v.constraints.clone(), v.layout_guides.clone(), v.appearance))
        .unwrap_or_default();
    if layer != 0 {
        unsafe { objc::msg_send(layer, "setDelegate:", &[0]) }; // that is this view
    }
    release_obj(layer);
    release_obj(app);
    for t in tracks {
        release_obj(t);
    }
    for c in cstrs {
        release_obj(c);
    }
    for g in guides {
        release_obj(g);
    }
    VEV_STATE.lock().unwrap_or_else(|e| e.into_inner()).remove(&this);
    forget_responder(this);
    super::text::forget_view(this);
    super::window::view_removed_everywhere(this);
    unsafe { slot_dealloc(this, sel) };
}

unsafe extern "C" fn track_init(this: u64, _: u64, r: NSRect, options: u64, owner: u64, user: u64) -> u64 {
    retain_obj(user);
    if let Some(t) = track(this) {
        *t = TrackState { rect: r, options, owner, user, view: 0, inside: options & 0x100 != 0 };
    }
    this
}
unsafe extern "C" fn track_rect(this: u64, _: u64) -> NSRect { track(this).map(|t| t.rect).unwrap_or_else(zero_rect) }
unsafe extern "C" fn track_opts(this: u64, _: u64) -> u64 { track(this).map(|t| t.options).unwrap_or(0) }
unsafe extern "C" fn track_owner(this: u64, _: u64) -> u64 { track(this).map(|t| t.owner).unwrap_or(0) }
unsafe extern "C" fn track_user(this: u64, _: u64) -> u64 { track(this).map(|t| t.user).unwrap_or(0) }

#[derive(Clone)]
struct AnimCtxState {
    duration: f64,
    timing_fn: u64,
    allows_implicit: bool,
    completion: u64,
}
impl Default for AnimCtxState {
    fn default() -> Self {
        Self { duration: 0.25, timing_fn: 0, allows_implicit: false, completion: 0 }
    }
}
thread_local! {
    static ANIM_STACK: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) };
}
fn anim_st(obj: u64) -> Option<&'static mut AnimCtxState> {
    st_of::<AnimCtxState>(obj, "NSAnimationContext")
}
fn anim_new() -> u64 {
    let o = objc::alloc_object(class("NSAnimationContext"));
    let _ = anim_st(o);
    o
}
unsafe extern "C" fn ret_self(this: u64, _: u64) -> u64 { this }
unsafe extern "C" fn anim_ctx_begin(_: u64, _: u64) {
    let o = anim_new();
    ANIM_STACK.with(|s| s.borrow_mut().push(o));
}
unsafe extern "C" fn anim_ctx_end(_: u64, _: u64) {
    let popped = ANIM_STACK.with(|s| s.borrow_mut().pop());
    if let Some(o) = popped {
        let comp = anim_st(o).map(|st| std::mem::take(&mut st.completion)).unwrap_or(0);
        if comp != 0 {
            crate::frameworks::blocks::invoke(comp as *mut u8);
            crate::frameworks::blocks::release(comp as *mut u8);
        }
        release_obj(o);
    }
}
unsafe extern "C" fn anim_ctx_current(_: u64, _: u64) -> u64 {
    ANIM_STACK.with(|s| {
        let mut v = s.borrow_mut();
        if let Some(&top) = v.last() {
            top
        } else {
            let o = anim_new();
            v.push(o);
            o
        }
    })
}
unsafe extern "C" fn anim_ctx_run_comp(_: u64, _: u64, changes: u64, comp: u64) {
    anim_ctx_begin(0, 0);
    let ctx = anim_ctx_current(0, 0);
    if comp != 0 {
        anim_ctx_set_comp(ctx, 0, comp);
    }
    if changes != 0 {
        crate::frameworks::blocks::invoke_args(changes as *mut u8, &[ctx]);
    }
    anim_ctx_end(0, 0);
}
unsafe extern "C" fn anim_ctx_run(c: u64, s: u64, changes: u64) {
    anim_ctx_run_comp(c, s, changes, 0);
}
unsafe extern "C" fn anim_ctx_dur(this: u64, _: u64) -> f64 {
    anim_st(this).map(|s| s.duration).unwrap_or(0.25)
}
unsafe extern "C" fn anim_ctx_set_dur(this: u64, _: u64, d: f64) {
    if let Some(s) = anim_st(this) { s.duration = d; }
}
unsafe extern "C" fn anim_ctx_tf(this: u64, _: u64) -> u64 {
    anim_st(this).map(|s| s.timing_fn).unwrap_or(0)
}
unsafe extern "C" fn anim_ctx_set_tf(this: u64, _: u64, tf: u64) {
    if let Some(s) = anim_st(this) {
        let old = s.timing_fn;
        s.timing_fn = tf;
        retain_obj(tf);
        release_obj(old);
    }
}
unsafe extern "C" fn anim_ctx_imp(this: u64, _: u64) -> u64 {
    yes(anim_st(this).map(|s| s.allows_implicit).unwrap_or(false))
}
unsafe extern "C" fn anim_ctx_set_imp(this: u64, _: u64, on: u8) {
    if let Some(s) = anim_st(this) { s.allows_implicit = on != 0; }
}
unsafe extern "C" fn anim_ctx_comp(this: u64, _: u64) -> u64 {
    anim_st(this).map(|s| s.completion).unwrap_or(0)
}
unsafe extern "C" fn anim_ctx_set_comp(this: u64, _: u64, b: u64) {
    if let Some(s) = anim_st(this) {
        let old = s.completion;
        s.completion = if b != 0 { crate::frameworks::blocks::copy(b as *const u8) as u64 } else { 0 };
        if old != 0 { crate::frameworks::blocks::release(old as *mut u8); }
    }
}
