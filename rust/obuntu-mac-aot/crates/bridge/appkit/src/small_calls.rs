//! What apps ask of views, windows, menus and fonts that had no home yet: what a control says of
//! itself to a screen reader, text styles, the size of a glyph, a view's shadow, the order of the
//! Tab key, and when a button acts.

use crate::more_calls::rect_of;
use crate::views::{mark_window_of_view_dirty, view_bounds_rect};
use crate::window::windows;
use obuntu_abi_foundation::invocation::call_typed;
use obuntu_abi_foundation::payload::override_method;
use obuntu_abi_foundation::props::{self, property, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGRect, CGSize};

fn number(o: Id, m: &str) -> usize {
    send(o, m, &[]) as usize
}

// ---------------------------------------------------------------- What it says of itself

/// The first class of these an object is one of says what it is.
const ROLES: &[(&str, &str)] = &[
    ("NSSecureTextField", "AXTextField"), ("NSSearchField", "AXTextField"), ("NSPopUpButton", "AXPopUpButton"), ("NSComboBox", "AXComboBox"), ("NSSwitch", "AXCheckBox"), ("NSButton", "AXButton"),
    ("NSSlider", "AXSlider"), ("NSStepper", "AXIncrementor"), ("NSSegmentedControl", "AXRadioGroup"), ("NSLevelIndicator", "AXLevelIndicator"), ("NSColorWell", "AXColorWell"), ("NSImageView", "AXImage"),
    ("NSProgressIndicator", "AXProgressIndicator"), ("NSTextView", "AXTextArea"), ("NSOutlineView", "AXOutline"), ("NSTableView", "AXTable"), ("NSCollectionView", "AXGrid"), ("NSScrollView", "AXScrollArea"), ("NSScroller", "AXScrollBar"),
    ("NSSplitView", "AXSplitGroup"), ("NSTabView", "AXTabGroup"), ("NSBox", "AXGroup"), ("NSWindow", "AXWindow"), ("NSApplication", "AXApplication"), ("NSMenuItem", "AXMenuItem"), ("NSMenu", "AXMenu"),
];
fn role_of(o: Id) -> &'static str {
    if is_a(o, "NSTextField") {
        return if asks(o, "isEditable", &[]) { "AXTextField" } else { "AXStaticText" };
    }
    ROLES.iter().find(|r| is_a(o, r.0)).map_or("AXUnknown", |r| r.1)
}
/// What was set, or else what the object itself says.
fn said(o: Id, key: &'static str, usual: impl FnOnce() -> Id) -> Id {
    let own = props::load(o, key) as Id;
    if own.is_null() { usual() } else { own }
}
fn first_of(o: Id, all: &[&str]) -> Id {
    all.iter().filter(|m| responds(o, m)).map(|m| send(o, m, &[])).find(|t| string(*t).is_some_and(|t| !t.is_empty())).unwrap_or(NIL)
}
extern "C-unwind" fn role(o: Id, _: Sel) -> Id {
    said(o, "accessibilityRole", || text(role_of(o)))
}
extern "C-unwind" fn role_words(o: Id, _: Sel) -> Id {
    said(o, "accessibilityRoleDescription", || {
        crate::carbon_more::role_description(send(o, "accessibilityRole", &[]), send(o, "accessibilitySubrole", &[]))
    })
}
extern "C-unwind" fn label(o: Id, _: Sel) -> Id {
    said(o, "accessibilityLabel", || {
        let image = if responds(o, "image") { send(o, "image", &[]) } else { NIL };
        if responds(image, "accessibilityDescription") { send(image, "accessibilityDescription", &[]) } else { NIL }
    })
}
extern "C-unwind" fn title(o: Id, _: Sel) -> Id {
    said(o, "accessibilityTitle", || first_of(o, &["title"]))
}
extern "C-unwind" fn help(o: Id, _: Sel) -> Id {
    said(o, "accessibilityHelp", || first_of(o, &["toolTip"]))
}
extern "C-unwind" fn identifier(o: Id, _: Sel) -> Id {
    said(o, "accessibilityIdentifier", || first_of(o, &["identifier"]))
}
extern "C-unwind" fn placeholder(o: Id, _: Sel) -> Id {
    said(o, "accessibilityPlaceholderValue", || first_of(o, &["placeholderString"]))
}
extern "C-unwind" fn value(o: Id, _: Sel) -> Id {
    said(o, "accessibilityValue", || {
        let one = |m: &str| send(class("NSNumber"), "numberWithInteger:", &[number(o, m)]);
        match role_of(o) {
            // What is typed in one of these is not to be read out.
            "AXTextField" if is_a(o, "NSSecureTextField") => NIL,
            "AXTextField" | "AXStaticText" | "AXComboBox" => send(o, "stringValue", &[]),
            "AXTextArea" => send(o, "string", &[]),
            "AXCheckBox" | "AXButton" => one("state"),
            "AXSlider" | "AXIncrementor" | "AXLevelIndicator" | "AXProgressIndicator" => {
                obuntu_abi_foundation::values::nsnumber_double(asks_real(o, "doubleValue"))
            }
            _ => NIL,
        }
    })
}
/// A plain view only holds others; what is more than that is there for the reader.
extern "C-unwind" fn is_element(o: Id, _: Sel) -> bool {
    const UNSET: u64 = 2;
    match props::load_or(o, "accessibilityElement", UNSET) {
        UNSET => role_of(o) != "AXUnknown",
        on => on & 0xff != 0,
    }
}
extern "C-unwind" fn is_enabled(o: Id, _: Sel) -> bool {
    const UNSET: u64 = 2;
    match props::load_or(o, "accessibilityEnabled", UNSET) {
        UNSET => !responds(o, "isEnabled") || asks(o, "isEnabled", &[]),
        on => on & 0xff != 0,
    }
}
extern "C-unwind" fn parent(o: Id, _: Sel) -> Id {
    said(o, "accessibilityParent", || {
        let above = if is_a(o, "NSView") { send(o, "superview", &[]) } else { NIL };
        if !above.is_null() {
            above
        } else if is_a(o, "NSView") {
            send(o, "window", &[])
        } else if is_a(o, "NSWindow") {
            crate::app::shared_application()
        } else if is_a(o, "NSMenuItem") {
            send(o, "menu", &[])
        } else {
            NIL
        }
    })
}
extern "C-unwind" fn children(o: Id, _: Sel) -> Id {
    said(o, "accessibilityChildren", || {
        let list_of = [("NSView", "subviews"), ("NSApplication", "windows"), ("NSMenu", "itemArray")];
        if is_a(o, "NSWindow") {
            let c = send(o, "contentView", &[]);
            return array(if c.is_null() { vec![] } else { vec![c] });
        }
        list_of.iter().find(|l| is_a(o, l.0)).map_or_else(|| array(vec![]), |l| send(o, l.1, &[]))
    })
}
extern "C-unwind" fn window_of(o: Id, _: Sel) -> Id {
    said(o, "accessibilityWindow", || if responds(o, "window") { send(o, "window", &[]) } else { NIL })
}
/// Where it is on the screen.
extern "C-unwind" fn on_screen(o: Id, _: Sel) -> CGRect {
    if is_a(o, "NSWindow") {
        return rect_of(o, "frame");
    }
    let w = if is_a(o, "NSView") { send(o, "window", &[]) } else { NIL };
    if w.is_null() {
        return CGRect::new(0.0, 0.0, 0.0, 0.0);
    }
    let b = view_bounds_rect(o as usize);
    let r = typed_rect(o, "convertRect:toView:", b, Some(NIL));
    typed_rect(w, "convertRectToScreen:", r, None)
}
fn bytes(v: &[f64]) -> Vec<u8> {
    v.iter().flat_map(|n| n.to_le_bytes()).collect()
}
/// Sends a message that takes a rectangle, and perhaps an object, and gives a rectangle.
fn typed_rect(o: Id, m: &str, r: CGRect, with: Option<Id>) -> CGRect {
    let sel = intern_sel(m);
    let mut given = vec![bytes(&[r.origin.x, r.origin.y, r.size.width, r.size.height])];
    given.extend(with.map(|w| (w as u64).to_le_bytes().to_vec()));
    let types: &[u8] = if with.is_some() { b"{CGRect={CGPoint=dd}{CGSize=dd}}@:{CGRect={CGPoint=dd}{CGSize=dd}}@" } else { b"{CGRect={CGPoint=dd}{CGSize=dd}}@:{CGRect={CGPoint=dd}{CGSize=dd}}" };
    let b = call_typed(o, sel, class_getMethodImplementation(object_getClass(o), sel), types, &given);
    let n = |i: usize| f64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap());
    CGRect::new(n(0), n(1), n(2), n(3))
}
/// Does what a click on it does.
extern "C-unwind" fn press(o: Id, _: Sel) -> bool {
    let can = is_a(o, "NSButton") && asks(o, "isEnabled", &[]);
    if can {
        send(o, "performClick:", &[0]);
    }
    can
}

// ---------------------------------------------------------------- Menus and windows

extern "C-unwind" fn set_items(menu: Id, _: Sel, items: Id) {
    // They may be this menu's own, which would go with it.
    let items: Vec<Held> = list(items).into_iter().map(Held::new).collect();
    send(menu, "removeAllItems", &[]);
    for i in &items {
        send(menu, "addItem:", &[i.get() as usize]);
    }
}
/// Whether a window can do what a menu item asks of it.
extern "C-unwind" fn window_can(w: Id, _: Sel, item: Id) -> bool {
    const CLOSABLE: usize = 1 << 1;
    const MINIATURIZABLE: usize = 1 << 2;
    const RESIZABLE: usize = 1 << 3;
    let has = |bit: usize| number(w, "styleMask") & bit != 0;
    match crate::documents::action_of(item).as_str() {
        "performClose:" => has(CLOSABLE),
        "performMiniaturize:" | "miniaturize:" => has(MINIATURIZABLE),
        "performZoom:" | "zoom:" => has(RESIZABLE),
        "toggleToolbarShown:" | "runToolbarCustomizationPalette:" => !send(w, "toolbar", &[]).is_null(),
        _ => true,
    }
}
/// A split view's own menu item is to show and hide its sidebar.
extern "C-unwind" fn split_can(c: Id, _: Sel, item: Id) -> bool {
    const SIDEBAR: usize = 1;
    crate::documents::action_of(item) != "toggleSidebar:" || list(send(c, "splitViewItems", &[])).into_iter().any(|i| number(i, "behavior") == SIDEBAR)
}
extern "C-unwind" fn set_visible(w: Id, _: Sel, on: bool) {
    send(w, if on { "orderFront:" } else { "orderOut:" }, &[0]);
}
extern "C-unwind" fn window_color(w: Id, _: Sel) -> Id {
    let Some((c, from)) = windows().lock().unwrap().get(&(w as usize)).map(|w| (w.background_color, w.background_from)) else { return NIL };
    if from != 0 { from as Id } else { crate::views::make_color(c[0], c[1], c[2], c[3]) }
}
/// The key each edge of a window (`NSRectEdge`) keeps its border under.
fn edge_key(edge: usize) -> &'static str {
    ["contentBorderLeft", "contentBorderBottom", "contentBorderRight", "contentBorderTop"][edge & 3]
}
extern "C-unwind" fn set_border(w: Id, _: Sel, thick: f64, edge: usize) {
    props::store(w, edge_key(edge), Kind::Real, thick.max(0.0).to_bits());
}
extern "C-unwind" fn border(w: Id, _: Sel, edge: usize) -> f64 {
    f64::from_bits(props::load(w, edge_key(edge)))
}
/// Joins what is in a window in the order it is read: by rows from the top, each from the left.
extern "C-unwind" fn join_keys(w: Id, _: Sel) {
    let top = send(w, "contentView", &[]);
    if top.is_null() {
        return;
    }
    fn gather(v: Id, all: &mut Vec<Id>) {
        all.push(v);
        let mut inside: Vec<(f64, f64, Id)> = list(send(v, "subviews", &[])).into_iter().map(|c| {
            let f = rect_of(c, "frame");
            let y = if asks(v, "isFlipped", &[]) { f.origin.y } else { -(f.origin.y + f.size.height) };
            (y, f.origin.x, c)
        }).collect();
        inside.sort_by(|a, b| (a.0, a.1).partial_cmp(&(b.0, b.1)).unwrap_or(std::cmp::Ordering::Equal));
        inside.into_iter().for_each(|c| gather(c.2, all));
    }
    let mut all = Vec::new();
    gather(top, &mut all);
    for (i, &v) in all.iter().enumerate() {
        send(v, "setNextKeyView:", &[all[(i + 1) % all.len()] as usize]);
    }
}

// ---------------------------------------------------------------- Views and controls

/// A view's shadow is that of its layer.
extern "C-unwind" fn set_shadow(v: Id, _: Sel, s: Id) {
    let s = Held::new(if s.is_null() { NIL } else { pooled_copy(s) });
    props::store(v, "shadow", Kind::Strong, s.get() as u64);
    if send(v, "layer", &[]).is_null() {
        if s.get().is_null() {
            return;
        }
        send(v, "setWantsLayer:", &[1]);
    }
    let l = send(v, "layer", &[]);
    let shape = if s.get().is_null() { None } else { crate::drawing::shadow_of(s.get()) };
    let one = |m: &str, t: &[u8], b: Vec<u8>| {
        let sel = intern_sel(m);
        call_typed(l, sel, class_getMethodImplementation(object_getClass(l), sel), t, &[b]);
    };
    if let Some(shape) = shape {
        let [r, g, b, a] = shape.color;
        let c = send(crate::views::make_color(r, g, b, a), "CGColor", &[]);
        send(l, "setShadowColor:", &[c as usize]);
        let offset = typed_size(s.get(), "shadowOffset");
        one("setShadowOffset:", b"v@:{CGSize=dd}", bytes(&[offset.width, offset.height]));
        one("setShadowRadius:", b"v@:d", bytes(&[shape.blur]));
        one("setShadowOpacity:", b"v@:f", 1f32.to_le_bytes().to_vec());
    } else {
        one("setShadowOpacity:", b"v@:f", 0f32.to_le_bytes().to_vec());
    }
    mark_window_of_view_dirty(v as usize);
}
/// A copy, so that a later change to the caller's shadow is not one to the view's.
fn pooled_copy(o: Id) -> Id {
    obuntu_abi_objc::dispatch::objc_autorelease(send(o, "copy", &[]))
}
fn typed_size(o: Id, m: &str) -> CGSize {
    let sel = intern_sel(m);
    let b = call_typed(o, sel, class_getMethodImplementation(object_getClass(o), sel), b"{CGSize=dd}@:", &[]);
    let n = |i: usize| f64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap());
    CGSize { width: n(0), height: n(1) }
}

const DOWN: usize = 1 << 1;
const UP: usize = 1 << 2;
const RIGHT_DOWN: usize = 1 << 3;
const RIGHT_UP: usize = 1 << 4;
/// Says at which events a control acts, and what said so before.
extern "C-unwind" fn act_on(c: Id, _: Sel, mask: usize) -> usize {
    let before = props::load_or(c, "sendActionOn", UP as u64);
    props::store(c, "sendActionOn", Kind::Int, mask as u64);
    before as usize
}
fn acts_on(c: Id, what: usize) -> bool {
    props::load_or(c, "sendActionOn", UP as u64) as usize & what != 0
}
/// Whether a button acts as soon as it is pressed.
pub(crate) fn acts_when_pressed(b: Id) -> bool {
    acts_on(b, DOWN)
}
/// Whether a button acts when it is let go of.
pub(crate) fn acts_when_let_go(b: Id) -> bool {
    acts_on(b, UP)
}
extern "C-unwind" fn right_down(b: Id, s: Sel, e: Id) {
    right(b, s, e, RIGHT_DOWN);
}
extern "C-unwind" fn right_up(b: Id, s: Sel, e: Id) {
    right(b, s, e, RIGHT_UP);
}
fn right(b: Id, s: Sel, e: Id, what: usize) {
    if acts_on(b, what) && asks(b, "isEnabled", &[]) {
        send(b, "performClick:", &[b as usize]);
    } else if !acts_on(b, RIGHT_DOWN | RIGHT_UP) {
        // As any other view: to its menu, or on to what is behind it.
        let f = class_getMethodImplementation(class("NSControl") as *const _, s);
        call_typed(b, s, f, b"v@:@", &[(e as u64).to_le_bytes().to_vec()]);
    }
}

/// The picture an image view shows: a symbol as the view's configuration has it.
pub(crate) fn image_shown(v: Id) -> Id {
    let (image, how) = (send(v, "image", &[]), props::load(v, "symbolConfiguration") as Id);
    if image.is_null() || how.is_null() {
        return image;
    }
    let made_of = |key, now: Id| props::load(v, key) == now as u64;
    if !made_of("shownImageOf", image) || !made_of("shownImageBy", how) {
        let i = send(image, "imageWithSymbolConfiguration:", &[how as usize]);
        props::store(v, "shownImage", Kind::Strong, i as u64);
        props::store(v, "shownImageOf", Kind::Strong, image as u64);
        props::store(v, "shownImageBy", Kind::Strong, how as u64);
    }
    let i = props::load(v, "shownImage") as Id;
    // What is no symbol has no other look.
    if i.is_null() { image } else { i }
}
extern "C-unwind" fn set_look(v: Id, _: Sel, how: Id) {
    props::store(v, "symbolConfiguration", Kind::Strong, how as u64);
    send(v, "invalidateIntrinsicContentSize", &[]);
    mark_window_of_view_dirty(v as usize);
}
extern "C-unwind" fn look(v: Id, _: Sel) -> Id {
    props::load(v, "symbolConfiguration") as Id
}

// ---------------------------------------------------------------- Fonts

/// The size and weight (`NSFontWeight`) of a text style on a Mac.
fn style_metrics(style: &str) -> (f64, f64) {
    const BOLD: f64 = 0.4;
    const MEDIUM: f64 = 0.23;
    match style.trim_start_matches("UICTFontTextStyle") {
        "Title0" => (26.0, 0.0),
        "Title1" => (22.0, 0.0),
        "Title2" => (17.0, 0.0),
        "Title3" => (15.0, 0.0),
        "Headline" => (13.0, BOLD),
        "Callout" => (12.0, 0.0),
        "Subhead" => (11.0, 0.0),
        "Footnote" | "Caption1" => (10.0, 0.0),
        "Caption2" => (10.0, MEDIUM),
        _ => (13.0, 0.0),
    }
}
extern "C-unwind" fn font_for_style(_: Id, _: Sel, style: Id, _options: Id) -> Id {
    let (size, weight) = style_metrics(&string(style).unwrap_or_default());
    let (c, sel) = (class("NSFont"), intern_sel("systemFontOfSize:weight:"));
    let b = call_typed(c, sel, class_getMethodImplementation(object_getClass(c), sel), b"@@:dd", &[bytes(&[size]), bytes(&[weight])]);
    u64::from_le_bytes(b[..8].try_into().unwrap()) as Id
}
extern "C-unwind" fn descriptor_for_style(_: Id, s: Sel, style: Id, options: Id) -> Id {
    send(font_for_style(NIL, s, style, options), "fontDescriptor", &[])
}
fn advances(font: Id, glyphs: &[u16]) -> Vec<CGSize> {
    let mut all = vec![CGSize { width: 0.0, height: 0.0 }; glyphs.len()];
    const ACROSS: u32 = 1;
    obuntu_bridge_cg::ct_font::ct_font_get_advances_for_glyphs(font, ACROSS, glyphs.as_ptr(), all.as_mut_ptr(), glyphs.len() as isize);
    all
}
extern "C-unwind" fn advance(font: Id, _: Sel, glyph: u16) -> CGSize {
    advances(font, &[glyph])[0]
}
extern "C-unwind" fn advance_wide(font: Id, _: Sel, glyph: u32) -> CGSize {
    advances(font, &[glyph as u16])[0]
}
extern "C-unwind" fn advances_into(font: Id, _: Sel, out: *mut CGSize, glyphs: *const u16, count: usize) {
    if !out.is_null() && !glyphs.is_null() {
        // SAFETY: the caller's two arrays of `count`.
        unsafe { std::slice::from_raw_parts_mut(out, count).copy_from_slice(&advances(font, std::slice::from_raw_parts(glyphs, count))) };
    }
}

pub(crate) fn register() {
    for c in ["NSResponder", "NSMenuItem", "NSMenu", "NSCell"] {
        let c = class(c);
        for key in ["accessibilityLabel", "accessibilityHelp", "accessibilityIdentifier", "accessibilityTitle", "accessibilityRole", "accessibilitySubrole", "accessibilityRoleDescription", "accessibilityPlaceholderValue", "accessibilityValueDescription"] {
            property(c as *mut _, key, Kind::Copy, None, 0);
        }
        for key in ["accessibilityValue", "accessibilityChildren", "accessibilityTitleUIElement", "accessibilityCustomActions", "accessibilityCustomRotors", "accessibilityMinValue", "accessibilityMaxValue", "accessibilityLinkedUIElements", "accessibilitySelectedChildren", "accessibilityVisibleChildren", "accessibilityContents", "accessibilityURL"] {
            property(c as *mut _, key, Kind::Strong, None, 0);
        }
        for key in ["accessibilityParent", "accessibilityWindow", "accessibilityTopLevelUIElement"] {
            property(c as *mut _, key, Kind::Assign, None, 0);
        }
        for key in ["accessibilityElement", "accessibilityEnabled", "accessibilityFocused", "accessibilitySelected", "accessibilityExpanded", "accessibilityHidden", "accessibilityModal", "accessibilityOrientation"] {
            let getter = format!("is{}{}", key[..1].to_uppercase(), &key[1..]);
            property(c as *mut _, key, Kind::Int, if key == "accessibilityOrientation" { None } else { Some(&getter) }, 0);
        }
        for (s, f) in [
            ("accessibilityRole", role as P), ("accessibilityRoleDescription", role_words as P), ("accessibilityLabel", label as P), ("accessibilityTitle", title as P), ("accessibilityHelp", help as P),
            ("accessibilityIdentifier", identifier as P), ("accessibilityPlaceholderValue", placeholder as P), ("accessibilityValue", value as P), ("isAccessibilityElement", is_element as P), ("isAccessibilityEnabled", is_enabled as P),
            ("accessibilityParent", parent as P), ("accessibilityChildren", children as P), ("accessibilityWindow", window_of as P), ("accessibilityFrame", on_screen as P), ("accessibilityPerformPress", press as P),
        ] {
            override_method(c as *mut _, s, f);
        }
    }

    methods(class("NSMenu"), &[("setItemArray:", set_items as P)]);
    methods(class("NSWindow"), &[
        ("setIsVisible:", set_visible as P), ("backgroundColor", window_color as P), ("setContentBorderThickness:forEdge:", set_border as P), ("contentBorderThicknessForEdge:", border as P), ("recalculateKeyViewLoop", join_keys as P),
    ]);
    for m in ["validateMenuItem:", "validateUserInterfaceItem:"] {
        methods(class("NSWindow"), &[(m, window_can as P)]);
        methods(class("NSSplitViewController"), &[(m, split_can as P)]);
    }
    let w = class("NSWindow") as *mut _;
    for e in 0..4 {
        property(w, edge_key(e), Kind::Real, None, 0);
    }
    property(class("NSViewController") as *mut _, "identifier", Kind::Copy, None, 0);
    property(class("NSView") as *mut _, "shadow", Kind::Strong, None, 0);
    override_method(class("NSView") as *mut _, "setShadow:", set_shadow as P);
    methods(class("NSControl"), &[("sendActionOn:", act_on as P)]);
    methods(class("NSButton"), &[("rightMouseDown:", right_down as P), ("rightMouseUp:", right_up as P)]);
    methods(class("NSImageView"), &[("symbolConfiguration", look as P), ("setSymbolConfiguration:", set_look as P)]);
    property(class("NSOpenPanel") as *mut _, "accessoryViewDisclosed", Kind::Int, Some("isAccessoryViewDisclosed"), 0);
    class_methods(class("NSFont"), &[("preferredFontForTextStyle:options:", font_for_style as P)]);
    class_methods(class("NSFontDescriptor"), &[("preferredFontDescriptorForTextStyle:options:", descriptor_for_style as P)]);
    methods(class("NSFont"), &[("advancementForCGGlyph:", advance as P), ("advancementForGlyph:", advance_wide as P), ("getAdvancements:forCGGlyphs:count:", advances_into as P)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(c: &str) -> Id {
        send(send(class(c), "alloc", &[]), "init", &[])
    }
    fn words(o: Id, m: &str) -> Option<String> {
        string(send(o, m, &[]))
    }

    #[test]
    fn controls_say_what_they_are() {
        crate::init_appkit_classes();
        let b = new("NSButton");
        send(b, "setTitle:", &[text("Save") as usize]);
        assert_eq!((words(b, "accessibilityRole").as_deref(), words(b, "accessibilityTitle").as_deref()), (Some("AXButton"), Some("Save")));
        assert!(asks(b, "isAccessibilityElement", &[]) && !asks(new("NSView"), "isAccessibilityElement", &[]));
        assert_eq!(words(new("NSPopUpButton"), "accessibilityRoleDescription").as_deref(), Some("pop up button"));
        send(b, "setAccessibilityLabel:", &[text("Keep it") as usize]);
        send(b, "setAccessibilityElement:", &[0]);
        assert_eq!(words(b, "accessibilityLabel").as_deref(), Some("Keep it"));
        assert!(!asks(b, "isAccessibilityElement", &[]));
        let v = new("NSView");
        send(v, "addSubview:", &[b as usize]);
        assert_eq!(send(b, "accessibilityParent", &[]), v);
        assert_eq!(list(send(v, "accessibilityChildren", &[])), [b]);
        let secret = new("NSSecureTextField");
        send(secret, "setStringValue:", &[text("hush") as usize]);
        assert!(send(secret, "accessibilityValue", &[]).is_null());
    }

    #[test]
    fn a_menu_takes_a_list_of_its_own_items_in_another_order() {
        crate::init_appkit_classes();
        let m = new("NSMenu");
        for t in ["one", "two"] {
            send(m, "addItemWithTitle:action:keyEquivalent:", &[text(t) as usize, 0, text("") as usize]);
        }
        let mut items = list(send(m, "itemArray", &[]));
        items.reverse();
        send(m, "setItemArray:", &[array(items) as usize]);
        let now: Vec<_> = list(send(m, "itemArray", &[])).into_iter().map(|i| words(i, "title").unwrap()).collect();
        assert_eq!(now, ["two", "one"]);
    }

    #[test]
    fn a_shadow_reaches_the_layer_and_goes_again() {
        crate::init_appkit_classes();
        let (v, s) = (new("NSView"), new("NSShadow"));
        send(v, "setShadow:", &[s as usize]);
        let opacity = |v: Id| obuntu_bridge_cg::ca_layers::layer_state_snapshot(send(v, "layer", &[])).unwrap().shadow_opacity;
        assert_eq!(opacity(v), 1.0);
        send(v, "setShadow:", &[0]);
        assert_eq!(opacity(v), 0.0);
        assert!(send(v, "shadow", &[]).is_null());
    }

    #[test]
    fn text_styles_and_glyphs_have_their_sizes() {
        crate::init_appkit_classes();
        let f = |s: &str| send(class("NSFont"), "preferredFontForTextStyle:options:", &[text(s) as usize, 0]);
        assert_eq!(asks_real(f("UICTFontTextStyleTitle0"), "pointSize"), 26.0);
        assert_eq!(asks_real(f("UICTFontTextStyleSubhead"), "pointSize"), 11.0);
        let one = |g: u16| advance(f("UICTFontTextStyleBody"), std::ptr::null(), g).width;
        assert!((30..60).any(|g| one(g) > 2.0) && (30..60).all(|g| one(g) < 26.0));
    }

    #[test]
    fn a_button_acts_when_it_is_told_to() {
        crate::init_appkit_classes();
        let b = new("NSButton");
        assert!(acts_when_let_go(b) && !acts_when_pressed(b));
        assert_eq!(send(b, "sendActionOn:", &[DOWN]) as usize, UP);
        assert!(!acts_when_let_go(b) && acts_when_pressed(b));
    }
}
