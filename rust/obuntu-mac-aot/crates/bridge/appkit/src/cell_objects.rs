//! `NSCell` and its kinds. Controls here do their own drawing and keep their own state, so a
//! cell is the other way of speaking to one: that of the control it belongs to, or, for a cell
//! an app uses by itself (in a table, say), one that is in no window. What a cell does not do
//! itself is the control's. A control whose cell is an app's own kind that draws is drawn by it.

use crate::more_calls::rect_of;
use crate::state::{store, view_is_flipped};
use obuntu_abi_foundation::invocation::call_typed;
use obuntu_abi_foundation::payload::override_method;
use obuntu_abi_foundation::props::{self, properties, property, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass, ObjcClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGContext, CGPoint, CGRect, CGSize};

/// Each kind of cell, what it is a kind of, and the control it is drawn as.
const KINDS: [(&str, &str, &str); 20] = [
    ("NSActionCell", "NSCell", "NSTextField"),
    ("NSTextFieldCell", "NSActionCell", "NSTextField"),
    ("NSSecureTextFieldCell", "NSTextFieldCell", "NSSecureTextField"),
    ("NSSearchFieldCell", "NSTextFieldCell", "NSSearchField"),
    ("NSComboBoxCell", "NSTextFieldCell", "NSComboBox"),
    ("NSTokenFieldCell", "NSTextFieldCell", "NSTokenField"),
    ("NSButtonCell", "NSActionCell", "NSButton"),
    ("NSMenuItemCell", "NSButtonCell", "NSButton"),
    ("NSPopUpButtonCell", "NSMenuItemCell", "NSPopUpButton"),
    ("NSImageCell", "NSCell", "NSImageView"),
    ("NSSliderCell", "NSActionCell", "NSSlider"),
    ("NSStepperCell", "NSActionCell", "NSStepper"),
    ("NSSegmentedCell", "NSActionCell", "NSSegmentedControl"),
    ("NSLevelIndicatorCell", "NSActionCell", "NSLevelIndicator"),
    ("NSDatePickerCell", "NSActionCell", "NSDatePicker"),
    ("NSPathCell", "NSActionCell", "NSPathControl"),
    ("NSFormCell", "NSActionCell", "NSTextField"),
    ("NSBrowserCell", "NSCell", "NSTextField"),
    ("NSTextAttachmentCell", "NSCell", "NSImageView"),
    ("NSColorWellCell", "NSActionCell", "NSColorWell"),
];

#[derive(Default)]
struct Cell {
    /// The control it belongs to, which has it and not the other way round.
    of: usize,
    /// Its own, for one that belongs to none.
    own: Held,
    /// The view it was last drawn in.
    seen_in: usize,
    drawing: bool,
}
fn cell<R>(o: Id, f: impl FnOnce(&mut Cell) -> R) -> R {
    with::<Cell, _>(o, f)
}
/// The control that stands for a cell.
fn behind(o: Id) -> Id {
    let (of, own) = cell(o, |c| (c.of as Id, c.own.get()));
    if !of.is_null() {
        return of;
    }
    if !own.is_null() {
        return own;
    }
    let name = KINDS.iter().rev().find(|k| !class(k.0).is_null() && is_a(o, k.0)).map_or("NSTextField", |k| k.2);
    let c = class(name);
    let c = if c.is_null() { class("NSControl") } else { c };
    let new = objc_autorelease(send(send(c, "alloc", &[]), "init", &[]));
    if name == "NSTextField" {
        for m in ["setBordered:", "setBezeled:", "setEditable:", "setDrawsBackground:"] {
            send(new, m, &[0]);
        }
    }
    cell(o, |c| c.own = Held::new(new));
    new
}
extern "C-unwind" fn forward_to(o: Id, _: Sel, what: Sel) -> Id {
    let c = behind(o);
    if class_getMethodImplementation(object_getClass(c), what).is_null() { NIL } else { c }
}
extern "C-unwind" fn answers(o: Id, _: Sel, what: Sel) -> bool {
    !class_getMethodImplementation(object_getClass(o), what).is_null() || !forward_to(o, std::ptr::null(), what).is_null()
}

// ---------------------------------------------------------------- Making one

extern "C-unwind" fn init_plain(o: Id, _: Sel) -> Id {
    cell(o, |_| ());
    o
}
extern "C-unwind" fn init_text(o: Id, _: Sel, t: Id) -> Id {
    let c = behind(o);
    send(c, if is_a(c, "NSButton") { "setTitle:" } else { "setStringValue:" }, &[t as usize]);
    o
}
extern "C-unwind" fn init_popup(o: Id, _: Sel, t: Id, pulls: bool) -> Id {
    let c = behind(o);
    send(c, "setPullsDown:", &[pulls as usize]);
    if !t.is_null() && string(t).is_some_and(|t| !t.is_empty()) {
        send(c, "addItemWithTitle:", &[t as usize]);
    }
    o
}
extern "C-unwind" fn init_image(o: Id, _: Sel, i: Id) -> Id {
    let c = behind(o);
    if responds(c, "setImage:") {
        send(c, "setImage:", &[i as usize]);
    } else {
        props::store(o, "image", Kind::Strong, i as u64);
    }
    o
}
/// What a copy takes along, where both have it.
const KEPT: [&str; 26] = [
    "font", "alignment", "lineBreakMode", "enabled", "tag", "target", "formatter", "textColor", "backgroundColor", "drawsBackground", "bordered", "bezeled", "bezelStyle", "editable", "selectable", "controlSize", "image", "alternateImage",
    "imagePosition", "imageScaling", "title", "alternateTitle", "minValue", "maxValue", "placeholderString", "usesSingleLineMode",
];
fn copy_state(from: Id, to: Id) {
    for k in KEPT {
        if [k.to_owned(), format!("is{}{}", k[..1].to_uppercase(), &k[1..])].iter().any(|m| responds(from, m)) {
            let v = send(from, "valueForKey:", &[text(k) as usize]);
            obuntu_abi_foundation::kvc::set_if_known(to, k, v);
        }
    }
    send(to, "setAction:", &[send(from, "action", &[]) as usize]);
    if is_a(from, "NSButton") {
        send(to, "setState:", &[send(from, "state", &[]) as usize]);
    } else if responds(from, "objectValue") {
        send(to, "setObjectValue:", &[send(from, "objectValue", &[]) as usize]);
    }
}
extern "C-unwind" fn copy(o: Id, _: Sel, _zone: usize) -> Id {
    let c = send(object_getClass(o) as Id, "alloc", &[]);
    let new = init_plain(c, std::ptr::null());
    copy_state(behind(o), behind(new));
    for k in ["representedObject", "backgroundStyle"] {
        let v = send(o, "valueForKey:", &[text(k) as usize]);
        obuntu_abi_foundation::kvc::set_if_known(new, k, v);
    }
    // An app's own kind keeps more: its variables are taken as they are.
    let (mut k, end) = (object_getClass(o), class("NSCell") as *const ObjcClass);
    while !k.is_null() && k != end {
        // SAFETY: both are of this class, which has the variable at this place.
        unsafe {
            for v in (*k).ivars.read().unwrap_or_else(|e| e.into_inner()).iter() {
                let (a, b) = ((o as *const u8).add(v.offset), (new as *mut u8).add(v.offset));
                std::ptr::copy_nonoverlapping(a, b, v.size);
                if v.encoding.starts_with('@') && v.size == 8 {
                    let held = *(b as *const Id);
                    if !held.is_null() {
                        objc_retain(held);
                    }
                }
            }
            k = (*k).superclass;
        }
    }
    new
}
extern "C-unwind" fn decode(o: Id, _: Sel, c: Id) -> Id {
    init_plain(o, std::ptr::null());
    let get = |k: &str| send(c, "decodeObjectForKey:", &[text(k) as usize]);
    let t = get("NSContents");
    if is_a(t, "NSString") {
        init_text(o, std::ptr::null(), t);
    }
    let f = get("NSSupport");
    if is_a(f, "NSFont") {
        send(behind(o), "setFont:", &[f as usize]);
    }
    o
}

// ---------------------------------------------------------------- Whose it is

extern "C-unwind" fn control_view(o: Id, _: Sel) -> Id {
    cell(o, |c| if c.of != 0 { c.of } else { c.seen_in }) as Id
}
extern "C-unwind" fn set_control_view(o: Id, _: Sel, v: Id) {
    cell(o, |c| c.seen_in = v as usize);
}
/// The cell of a control: the one it was given, or one made to speak to it through.
extern "C-unwind" fn cell_of(v: Id, _: Sel) -> Id {
    let had = props::load(v, "cell") as Id;
    if !had.is_null() {
        return had;
    }
    let own = send(object_getClass(v) as Id, "cellClass", &[]);
    if own.is_null() {
        return NIL;
    }
    let new = objc_autorelease(send(send(own, "alloc", &[]), "init", &[]));
    attach(v, new);
    new
}
fn attach(v: Id, c: Id) {
    let old = props::load(v, "cell") as Id;
    if !old.is_null() && old != c {
        cell(old, |c| c.of = 0);
    }
    props::store(v, "cell", Kind::Strong, c as u64);
    if !c.is_null() {
        cell(c, |x| x.of = v as usize);
    }
}
extern "C-unwind" fn set_cell(v: Id, _: Sel, c: Id) {
    let own = if c.is_null() { Held::default() } else { cell(c, |c| c.own.clone()) };
    if !own.get().is_null() {
        copy_state(own.get(), v);
    }
    attach(v, c);
    crate::views::mark_window_of_view_dirty(v as usize);
}
/// The kind of cell a control gets when it is made, by class.
static USUAL: std::sync::Mutex<Vec<(usize, usize)>> = std::sync::Mutex::new(Vec::new());
extern "C-unwind" fn cell_class(c: Id, _: Sel) -> Id {
    let set = USUAL.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let mut k = c as *const ObjcClass;
    while !k.is_null() {
        if let Some(u) = set.iter().find(|u| u.0 == k as usize) {
            return u.1 as Id;
        }
        // SAFETY: a class.
        k = unsafe { (*k).superclass };
    }
    let is = |n: &str| !class(n).is_null() && asks(c, "isSubclassOfClass:", &[class(n) as usize]);
    // The last that fits is the most particular one.
    let found = KINDS.iter().filter(|k| k.0 != "NSActionCell" && k.0 != "NSFormCell" && k.0 != "NSBrowserCell" && k.0 != "NSMenuItemCell" && k.0 != "NSTextAttachmentCell").filter(|k| is(k.2)).last();
    class(found.map_or("NSActionCell", |k| k.0))
}
extern "C-unwind" fn set_cell_class(c: Id, _: Sel, kind: Id) {
    let mut all = USUAL.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|u| u.0 != c as usize);
    all.push((c as usize, kind as usize));
}
/// For what comes from a file: the cell of a control is of an app's kind.
pub(crate) fn give_kind(v: Id, name: &str) {
    let k = class(name);
    if !k.is_null() && is_a(v, "NSControl") && asks(k, "isSubclassOfClass:", &[class("NSCell") as usize]) {
        attach(v, objc_autorelease(send(send(k, "alloc", &[]), "init", &[])));
    }
}

// ---------------------------------------------------------------- Drawing

/// Draws a control as if it were at a place of the view that is being drawn.
fn draw_control(c: Id, at: CGRect, over: Id) {
    let gfx = send(class("NSGraphicsContext"), "currentContext", &[]);
    let ctx = if gfx.is_null() { std::ptr::null_mut() } else { send(gfx, "CGContext", &[]).cast::<CGContext>() };
    if ctx.is_null() {
        return;
    }
    // SAFETY: the context that is drawn to now.
    let ctx = unsafe { &mut *ctx };
    if let Some(v) = store().lock().unwrap().views.get_mut(&(c as usize)) {
        v.frame = CGRect::new(0.0, 0.0, at.size.width, at.size.height);
    }
    let flipped = if over.is_null() { asks(gfx, "isFlipped", &[]) } else { view_is_flipped(over as usize) };
    ctx.save_gstate();
    if flipped {
        ctx.translate_ctm(at.origin.x, at.origin.y);
    } else {
        ctx.translate_ctm(at.origin.x, at.origin.y + at.size.height);
        ctx.scale_ctm(1.0, -1.0);
    }
    crate::state::render_view_tree(c as usize, ctx);
    ctx.restore_gstate();
}
fn is_ours(o: Id, m: &str, own: P) -> bool {
    class_getMethodImplementation(object_getClass(o), intern_sel(m)) == own
}
fn rects(r: CGRect) -> Vec<u8> {
    [r.origin.x, r.origin.y, r.size.width, r.size.height].iter().flat_map(|v| v.to_le_bytes()).collect()
}
fn tell_draw(o: Id, m: &str, r: CGRect, over: Id) {
    let sel = intern_sel(m);
    call_typed(o, sel, class_getMethodImplementation(object_getClass(o), sel), b"v@:{CGRect={CGPoint=dd}{CGSize=dd}}@", &[rects(r), (over as u64).to_le_bytes().to_vec()]);
}
extern "C-unwind" fn draw(o: Id, _: Sel, r: CGRect, over: Id) {
    cell(o, |c| c.seen_in = over as usize);
    if !is_ours(o, "drawInteriorWithFrame:inView:", draw_interior as P) {
        return tell_draw(o, "drawInteriorWithFrame:inView:", r, over);
    }
    draw_interior(o, std::ptr::null(), r, over);
}
extern "C-unwind" fn draw_interior(o: Id, _: Sel, r: CGRect, over: Id) {
    let c = behind(o);
    if cell(o, |c| c.of != 0) && c == over {
        // Its own control: the way that would draw without an app's cell.
        if !cell(o, |c| std::mem::replace(&mut c.drawing, true)) {
            let sel = intern_sel("drawRect:");
            let imp = class_getMethodImplementation(object_getClass(c), sel);
            let rect = obuntu_abi_darwin::guest_call::GuestRect { x: r.origin.x, y: r.origin.y, w: r.size.width, h: r.size.height };
            obuntu_abi_darwin::guest_call::call_c_with_rect(imp as usize, &[c as u64, sel as u64], rect);
            cell(o, |c| c.drawing = false);
        }
        return;
    }
    draw_control(c, r, over);
}
/// Draws a control by its cell, if that is an app's kind which draws. Says whether it did.
pub(crate) fn draws(v: usize) -> bool {
    let v = v as Id;
    let known = store().lock().unwrap().views.contains_key(&(v as usize));
    if !known || !is_a(v, "NSControl") {
        return false;
    }
    let set = props::load(v, "cell") as Id;
    // A class may say which kind its controls get without any being asked for.
    let c = if set.is_null() && !USUAL.lock().unwrap_or_else(|e| e.into_inner()).is_empty() { cell_of(v, std::ptr::null()) } else { set };
    if c.is_null() || cell(c, |c| c.drawing) || is_ours(c, "drawWithFrame:inView:", draw as P) && is_ours(c, "drawInteriorWithFrame:inView:", draw_interior as P) {
        return false;
    }
    tell_draw(c, "drawWithFrame:inView:", rect_of(v, "bounds"), v);
    true
}
extern "C-unwind" fn highlight(o: Id, _: Sel, on: bool, r: CGRect, over: Id) {
    send(o, "setHighlighted:", &[on as usize]);
    tell_draw(o, "drawWithFrame:inView:", r, over);
}

// ---------------------------------------------------------------- Sizes

fn size_of(c: Id, within: CGSize) -> CGSize {
    let sel = intern_sel(if responds(c, "sizeThatFits:") { "sizeThatFits:" } else { "intrinsicContentSize" });
    let imp = class_getMethodImplementation(object_getClass(c), sel);
    let given = [within.width, within.height].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
    let b = if responds(c, "sizeThatFits:") { call_typed(c, sel, imp, b"{CGSize=dd}@:{CGSize=dd}", &[given]) } else { call_typed(c, sel, imp, b"{CGSize=dd}@:", &[]) };
    let n = |i: usize| f64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap()).max(0.0);
    CGSize { width: n(0), height: n(1) }
}
extern "C-unwind" fn own_size(o: Id, _: Sel) -> CGSize {
    size_of(behind(o), CGSize { width: 10_000.0, height: 10_000.0 })
}
extern "C-unwind" fn own_size_in(o: Id, _: Sel, r: CGRect) -> CGSize {
    size_of(behind(o), r.size)
}
extern "C-unwind" fn all_of(_: Id, _: Sel, r: CGRect) -> CGRect {
    r
}
extern "C-unwind" fn title_rect(o: Id, s: Sel, r: CGRect) -> CGRect {
    // Text is beside the picture, a little in from the edge.
    const INSET: f64 = 2.0;
    let i = image_rect(o, s, r);
    let left = if i.size.width > 0.0 { i.size.width + INSET * 2.0 } else { INSET };
    CGRect::new(r.origin.x + left, r.origin.y, (r.size.width - left - INSET).max(0.0), r.size.height)
}
extern "C-unwind" fn image_rect(o: Id, _: Sel, r: CGRect) -> CGRect {
    let i = send(o, "image", &[]);
    if i.is_null() {
        return CGRect::new(r.origin.x, r.origin.y, 0.0, 0.0);
    }
    if is_a(o, "NSImageCell") {
        return r;
    }
    let side = r.size.height.min(r.size.width);
    CGRect::new(r.origin.x, r.origin.y, side, r.size.height)
}
extern "C-unwind" fn expansion(_: Id, _: Sel, _: CGRect, _: Id) -> CGRect {
    CGRect::new(0.0, 0.0, 0.0, 0.0)
}

// ---------------------------------------------------------------- What it is

extern "C-unwind" fn kind(o: Id, _: Sel) -> usize {
    const TEXT: usize = 1;
    const IMAGE: usize = 2;
    if is_a(o, "NSImageCell") || !(props::load(o, "image") as Id).is_null() { IMAGE } else { TEXT }
}
extern "C-unwind" fn set_kind(_: Id, _: Sel, _: usize) {}
extern "C-unwind" fn own_menu(_: Id, _: Sel) -> Id {
    NIL
}
extern "C-unwind" fn get_highlighted(o: Id, _: Sel) -> bool {
    props::load(o, "highlighted") != 0
}
extern "C-unwind" fn set_highlighted(o: Id, _: Sel, on: bool) {
    props::store(o, "highlighted", Kind::Int, on as u64);
    let v = cell(o, |c| c.of);
    if v != 0 {
        crate::views::mark_window_of_view_dirty(v);
    }
}
/// Follows the pointer from a press to its release, for an app's kind of cell that wants to.
extern "C-unwind" fn start(_: Id, _: Sel, _at: CGPoint, _over: Id) -> bool {
    true
}
extern "C-unwind" fn go_on(_: Id, _: Sel, _from: CGPoint, _to: CGPoint, _over: Id) -> bool {
    true
}
extern "C-unwind" fn stop(_: Id, _: Sel, _from: CGPoint, _to: CGPoint, _over: Id, _up: bool) {}
extern "C-unwind" fn track(o: Id, _: Sel, event: Id, r: CGRect, over: Id, until_up: bool) -> bool {
    const UP: usize = 2;
    const DRAGGED: usize = 6;
    let at = |e: Id| {
        let p = crate::indicators::pointer(over, e);
        CGPoint { x: p.x, y: p.y }
    };
    let point = |p: CGPoint| [p.x, p.y].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
    let word = |v: Id| (v as u64).to_le_bytes().to_vec();
    let tell = |m: &str, types: &[u8], given: &[Vec<u8>]| {
        let sel = intern_sel(m);
        call_typed(o, sel, class_getMethodImplementation(object_getClass(o), sel), types, given)
    };
    let mut last = at(event);
    if tell("startTrackingAt:inView:", b"B@:{CGPoint=dd}@", &[point(last), word(over)]) == [0] {
        return false;
    }
    let app = crate::app::shared_application();
    loop {
        let e = send(app, "nextEventMatchingMask:untilDate:inMode:dequeue:", &[1 << UP | 1 << DRAGGED, send(class("NSDate"), "distantFuture", &[]) as usize, text("NSEventTrackingRunLoopMode") as usize, 1]);
        if e.is_null() {
            return false;
        }
        let now = at(e);
        let up = send(e, "type", &[]) as usize == UP;
        let inside = now.x >= r.origin.x && now.y >= r.origin.y && now.x < r.origin.x + r.size.width && now.y < r.origin.y + r.size.height;
        let more = !up && tell("continueTracking:at:inView:", b"B@:{CGPoint=dd}{CGPoint=dd}@", &[point(last), point(now), word(over)]) != [0];
        if up || !more || !inside && !until_up {
            tell("stopTracking:at:inView:mouseIsUp:", b"v@:{CGPoint=dd}{CGPoint=dd}@B", &[point(last), point(now), word(over), vec![up as u8]]);
            return up && inside;
        }
        last = now;
    }
}
/// `NSCellHitResult`: what of a cell a click is on.
extern "C-unwind" fn hit(o: Id, _: Sel, _event: Id, _r: CGRect, _over: Id) -> usize {
    const CONTENT: usize = 1;
    const TEXT: usize = 2;
    const TRACKS: usize = 4;
    CONTENT | if is_a(o, "NSButtonCell") || is_a(o, "NSSliderCell") { TRACKS } else if is_a(o, "NSTextFieldCell") && asks(o, "isEditable", &[]) { TEXT } else { 0 }
}
extern "C-unwind" fn mostly_no(_: Id, _: Sel) -> bool {
    false
}
extern "C-unwind" fn perform_click_in(o: Id, _: Sel, _r: CGRect, _over: Id) {
    send(behind(o), "performClick:", &[0]);
}
extern "C-unwind" fn update_cell(v: Id, _: Sel, _: Id) {
    crate::views::mark_window_of_view_dirty(v as usize);
}

pub fn register() {
    let base = define::<Cell>("NSCell", "NSObject");
    methods(base, &[
        ("init", init_plain as P), ("initTextCell:", init_text as P), ("initImageCell:", init_image as P), ("initWithCoder:", decode as P), ("copyWithZone:", copy as P), ("forwardingTargetForSelector:", forward_to as P),
        ("controlView", control_view as P), ("setControlView:", set_control_view as P), ("drawWithFrame:inView:", draw as P), ("drawInteriorWithFrame:inView:", draw_interior as P), ("highlight:withFrame:inView:", highlight as P),
        ("cellSize", own_size as P), ("cellSizeForBounds:", own_size_in as P), ("titleRectForBounds:", title_rect as P), ("imageRectForBounds:", image_rect as P), ("drawingRectForBounds:", all_of as P), ("expansionFrameWithFrame:inView:", expansion as P),
        ("type", kind as P), ("setType:", set_kind as P), ("isHighlighted", get_highlighted as P), ("setHighlighted:", set_highlighted as P), ("startTrackingAt:inView:", start as P), ("continueTracking:at:inView:", go_on as P),
        ("stopTracking:at:inView:mouseIsUp:", stop as P), ("trackMouse:inRect:ofView:untilMouseUp:", track as P), ("hitTestForEvent:inRect:ofView:", hit as P), ("isOpaque", mostly_no as P), ("menu", own_menu as P),
    ]);
    override_method(base as *mut _, "respondsToSelector:", answers as P);
    let b = base as *mut _;
    properties(b, Kind::Strong, &["representedObject"]);
    for k in ["backgroundStyle", "focusRingType", "showsFirstResponder", "sendsActionOnEndEditing", "userInterfaceLayoutDirection", "truncatesLastVisibleLine", "interiorBackgroundStyle"] {
        property(b, k, Kind::Int, None, 0);
    }
    for (name, parent, _) in KINDS {
        define::<Cell>(name, parent);
    }
    methods(class("NSPopUpButtonCell"), &[("initTextCell:pullsDown:", init_popup as P), ("performClickWithFrame:inView:", perform_click_in as P)]);
    let drawn_part = class("NSButtonCell");
    methods(drawn_part, &[("performClickWithFrame:inView:", perform_click_in as P)]);
    let c = class("NSControl");
    methods(c, &[("cell", cell_of as P), ("setCell:", set_cell as P), ("selectedCell", cell_of as P), ("updateCell:", update_cell as P), ("updateCellInside:", update_cell as P), ("drawCell:", update_cell as P)]);
    class_methods(c, &[("cellClass", cell_class as P), ("setCellClass:", set_cell_class as P)]);
    methods(c, &[("isHighlighted", get_highlighted as P), ("setHighlighted:", set_control_highlighted as P)]);
}
extern "C-unwind" fn set_control_highlighted(v: Id, _: Sel, on: bool) {
    props::store(v, "highlighted", Kind::Int, on as u64);
    crate::views::mark_window_of_view_dirty(v as usize);
}

#[cfg(test)]
mod tests {
    use super::*;

    static DRAWN: std::sync::Mutex<Vec<(CGRect, usize)>> = std::sync::Mutex::new(Vec::new());
    extern "C-unwind" fn own_draw(_: Id, _: Sel, r: CGRect, over: Id) {
        DRAWN.lock().unwrap().push((r, over as usize));
    }

    #[test]
    fn a_cell_speaks_for_its_control_or_for_itself() {
        crate::init_appkit_classes();
        let new = |c: &str| objc_autorelease(send(send(class(c), "alloc", &[]), "init", &[]));
        let b = new("NSButton");
        let c = send(b, "cell", &[]);
        assert!(is_a(c, "NSButtonCell") && send(b, "cell", &[]) == c && send(c, "controlView", &[]) == b);
        assert!(asks(c, "respondsToSelector:", &[intern_sel("setBezelStyle:") as usize]) && !asks(c, "respondsToSelector:", &[intern_sel("noSuchThing") as usize]));
        let forwarded = |o: Id, m: &str, a: usize| {
            // As an app sends it.
            let f: extern "C-unwind" fn(Id, Sel, usize) -> usize = unsafe { std::mem::transmute(obuntu_abi_objc::dispatch::objc_msgSend_x64_trampoline as *const ()) };
            f(o, intern_sel(m), a)
        };
        forwarded(c, "setTitle:", text("Save") as usize);
        assert_eq!(string(send(b, "title", &[])).unwrap(), "Save");
        assert!(is_a(send(new("NSPopUpButton"), "cell", &[]), "NSPopUpButtonCell"));

        let alone = objc_autorelease(send(send(class("NSTextFieldCell"), "alloc", &[]), "initTextCell:", &[text("one") as usize]));
        let other = objc_autorelease(copy(alone, std::ptr::null(), 0));
        forwarded(other, "setStringValue:", text("two") as usize);
        assert_eq!(string(forwarded(alone, "stringValue", 0) as Id).unwrap(), "one");
        assert!(own_size(alone, std::ptr::null()).width > 10.0);

        let k = obuntu_abi_foundation::payload::subclass("CellTestOwn", "NSTextFieldCell");
        methods(k, &[("drawInteriorWithFrame:inView:", own_draw as P)]);
        let f = new("NSTextField");
        give_kind(f, "CellTestOwn");
        if let Some(v) = store().lock().unwrap().views.get_mut(&(f as usize)) {
            v.frame = CGRect::new(5.0, 5.0, 60.0, 20.0);
        }
        let mut ctx = CGContext::new(80, 30);
        crate::state::render_view_tree(f as usize, &mut ctx);
        assert_eq!(*DRAWN.lock().unwrap(), [(CGRect::new(0.0, 0.0, 60.0, 20.0), f as usize)]);
    }
}
