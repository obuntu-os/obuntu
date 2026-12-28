//! `NSToolbar` and its items. The desktop gives windows no title bar, so the toolbar is a
//! strip on top of the window's content, with the window's title in it.

use crate::controls::view;
use crate::drawing::{colour, context};
use crate::state::{store, ViewKind, ViewState};
use crate::views::{mark_window_of_view_dirty, set_view_frame, view_add_subview, view_bounds_rect};
use crate::window::windows;
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_bridge_cg::{CGRect, CGSize, CTFont, CTLine};

fn number(o: Id, m: &str) -> usize {
    send(o, m, &[]) as usize
}
fn yes(o: Id, m: &str) -> bool {
    asks(o, m, &[])
}
fn semantic(name: &str) -> [f32; 4] {
    colour(send(class("NSColor"), name, &[]))
}
fn new(name: &str) -> Id {
    objc_autorelease(send(send(class(name), "alloc", &[]), "init", &[]))
}

// ---------------------------------------------------------------- The strip in the window

const TALL: f64 = 52.0;
const COMPACT: f64 = 40.0;
/// `NSWindowStyleMaskFullSizeContentView`: the content goes on under the toolbar.
const FULL_SIZE: usize = 1 << 15;
fn of(win: usize) -> (Id, usize, usize) {
    windows().lock().unwrap().get(&win).map_or((NIL, 0, 0), |w| (w.toolbar as Id, w.style_mask, w.toolbar_style as usize))
}
/// How much of the top of a window its toolbar takes.
pub(crate) fn height(win: usize) -> f64 {
    let (t, _, style) = of(win);
    const UNIFIED_COMPACT: usize = 4;
    if t.is_null() || !yes(t, "isVisible") {
        0.0
    } else if style == UNIFIED_COMPACT {
        COMPACT
    } else {
        TALL
    }
}
/// How much smaller a window's content is than the window.
pub(crate) fn above_content(win: usize) -> f64 {
    if of(win).1 & FULL_SIZE != 0 { 0.0 } else { height(win) }
}
/// How much of a view's top the toolbar lies over.
pub fn covers(v: usize) -> f64 {
    let win = view(v as Id).map_or(0, |v| v.window);
    if win == 0 || of(win).1 & FULL_SIZE == 0 {
        return 0.0;
    }
    let h = height(win);
    let whole = windows().lock().unwrap().get(&win).map_or(0.0, |w| w.frame.size.height);
    let r = crate::views::convert_rect(view_bounds_rect(v), v, 0);
    let from_top = whole - r.origin.y - r.size.height;
    (h - from_top.max(0.0)).clamp(0.0, h)
}
/// Puts the strip where it belongs, and makes it when it is first needed.
pub(crate) fn place(win: usize) {
    let (t, _, _) = of(win);
    let known = props::load(win as Id, "toolbarStrip") as Id;
    let h = height(win);
    if h == 0.0 {
        if !known.is_null() {
            send(known, "removeFromSuperview", &[]);
            props::store(win as Id, "toolbarStrip", Kind::Strong, 0);
        }
        return;
    }
    let Some((frame_view, size)) = windows().lock().unwrap().get(&win).map(|w| (w.frame_view, w.frame.size)) else { return };
    let strip = if known.is_null() {
        let s = new("_ObuntuToolbarView");
        store().lock().unwrap().views.insert(s as usize, ViewState::new(ViewKind::Plain, CGRect::default()));
        props::store(win as Id, "toolbarStrip", Kind::Strong, s as u64);
        s
    } else {
        known
    };
    props::store(strip, "toolbar", Kind::Assign, t as u64);
    props::store(t, "strip", Kind::Assign, strip as u64);
    props::store(t, "window", Kind::Assign, win as u64);
    if view(strip).is_some_and(|v| v.superview != frame_view) {
        view_add_subview(frame_view as Id, strip);
    }
    // The frame view counts up from its foot.
    set_view_frame(strip, CGRect::new(0.0, size.height - h, size.width, h));
    arrange(strip);
}
/// A window that gets a toolbar grows by it, so that its content stays as large.
pub(crate) fn was_set(win: usize, old: Id, before: f64) {
    if !old.is_null() {
        props::store(old, "window", Kind::Assign, 0);
    }
    let more = above_content(win) - before;
    let size = windows().lock().unwrap().get(&win).map(|w| w.frame.size);
    if let (Some(s), true) = (size, more != 0.0) {
        crate::window::set_frame_size(win, s.width, s.height + more);
    }
    crate::window::refill(win);
}

fn toolbar(strip: Id) -> Id {
    props::load(strip, "toolbar") as Id
}
/// What shows an item: its own view, or a button.
fn face(i: Id) -> Id {
    let own = send(i, "view", &[]);
    if !own.is_null() {
        return own;
    }
    let known = props::load(i, "face") as Id;
    let b = if known.is_null() {
        let b = new("NSButton");
        props::store(i, "face", Kind::Strong, b as u64);
        props::store(b, "toolbarItem", Kind::Assign, i as u64);
        const MOMENTARY: usize = 7;
        send(b, "setButtonType:", &[MOMENTARY]);
        send(b, "setTarget:", &[i as usize]);
        send(b, "setAction:", &[obuntu_abi_objc::selector::intern_sel("_obuntuPress:") as usize]);
        b
    } else {
        known
    };
    let image = send(i, "image", &[]);
    let title = string(send(i, "title", &[])).unwrap_or_default();
    let label = string(send(i, "label", &[])).unwrap_or_default();
    // Without a picture its name stands for it.
    let shown = if !title.is_empty() { title } else if image.is_null() { label } else { String::new() };
    send(b, "setImage:", &[image as usize]);
    send(b, "setTitle:", &[text(&shown) as usize]);
    const ONLY_IMAGE: usize = 1;
    const BEFORE: usize = 7;
    send(b, "setImagePosition:", &[if image.is_null() { 0 } else if shown.is_empty() { ONLY_IMAGE } else { BEFORE }]);
    send(b, "setBordered:", &[(yes(i, "isBordered") && !shown.is_empty()) as usize]);
    b
}
fn wide(i: Id, v: Id) -> CGSize {
    let least = sizes(i, |s| s.0);
    let most = sizes(i, |s| s.1);
    let own = send(i, "view", &[]);
    let mut s = if own.is_null() {
        let (w, _) = crate::autolayout::size_of(v);
        CGSize { width: w.max(36.0), height: 28.0 }
    } else {
        let f: extern "C-unwind" fn(Id, Sel) -> CGSize = unsafe {
            std::mem::transmute(obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(v), obuntu_abi_objc::selector::intern_sel("fittingSize")))
        };
        let fit = f(v, obuntu_abi_objc::selector::intern_sel("fittingSize"));
        let now = view(v).map_or(CGSize::default(), |v| v.frame.size);
        CGSize { width: if fit.width > 0.0 { fit.width } else { now.width }, height: if fit.height > 0.0 { fit.height } else { now.height } }
    };
    if least.width > 0.0 {
        s.width = s.width.max(least.width);
    }
    if most.width > 0.0 && most.width < 10_000.0 {
        s.width = s.width.min(most.width.max(least.width));
    }
    CGSize { width: s.width, height: s.height.clamp(1.0, COMPACT) }
}
fn name(i: Id) -> String {
    string(send(i, "itemIdentifier", &[])).unwrap_or_default()
}
fn is_flexible(i: Id) -> bool {
    name(i) == "NSToolbarFlexibleSpaceItem"
}
const GAP: f64 = 8.0;
const EDGE: f64 = 12.0;
/// Lays the items out: those that go back and forth, the title, and the others, with what is
/// left over in the spaces that stretch.
fn arrange(strip: Id) {
    let t = toolbar(strip);
    if t.is_null() {
        return;
    }
    let b = view_bounds_rect(strip as usize).size;
    let win = view(strip).map_or(0, |v| v.window);
    let mut all = list(send(t, "items", &[]));
    all.sort_by_key(|&i| !yes(i, "isNavigational"));
    let title = title_of(win);
    let title_wide = if title.is_empty() { 0.0 } else { CTLine::new(&title, CTFont::styled("", 15.0, true), None).measure_width().ceil() + 2.0 * GAP };
    let parts: Vec<(Id, Id, CGSize)> = all
        .iter()
        .map(|&i| {
            let kind = name(i);
            match kind.as_str() {
                "NSToolbarFlexibleSpaceItem" => (i, NIL, CGSize { width: 0.0, height: 0.0 }),
                "NSToolbarSpaceItem" => (i, NIL, CGSize { width: 32.0, height: 0.0 }),
                "NSToolbarSeparatorItem" => (i, NIL, CGSize { width: 12.0, height: 0.0 }),
                "NSToolbarSidebarTrackingSeparatorItemIdentifier" => (i, NIL, CGSize { width: 0.0, height: 0.0 }),
                _ => {
                    let v = face(i);
                    (i, v, wide(i, v))
                }
            }
        })
        .collect();
    let nav = all.iter().take_while(|&&i| yes(i, "isNavigational")).count();
    let used: f64 = parts.iter().map(|p| p.2.width + GAP).sum::<f64>() + title_wide + 2.0 * EDGE;
    let stretch = all.iter().filter(|&&i| is_flexible(i)).count();
    let spare = (b.width - used).max(0.0);
    // Without a space that stretches, what comes after the title keeps to the right.
    let push = if stretch == 0 { spare } else { 0.0 };
    let mut x = EDGE;
    let mut seen: Vec<Id> = Vec::new();
    for (n, (i, v, s)) in parts.iter().enumerate() {
        if n == nav {
            props::store(strip, "titleAt", Kind::Real, (x + if nav > 0 { GAP } else { 0.0 }).to_bits());
            x += title_wide + push;
        }
        let w = if is_flexible(*i) { spare / stretch.max(1) as f64 } else { s.width };
        if !v.is_null() {
            // What no longer fits is left out, from the end.
            let fits = x + w <= b.width - EDGE + 0.5;
            if fits {
                set_view_frame(*v, CGRect::new(x, ((b.height - s.height) * 0.5).round(), w, s.height));
                if view(*v).is_some_and(|x| x.superview != strip as usize) {
                    view_add_subview(strip, *v);
                }
                seen.push(*v);
            }
        }
        x += w + GAP;
    }
    if nav == parts.len() {
        props::store(strip, "titleAt", Kind::Real, (x + if nav > 0 { GAP } else { 0.0 }).to_bits());
    }
    for v in list(send(strip, "subviews", &[])) {
        if !seen.contains(&v) {
            send(v, "removeFromSuperview", &[]);
        }
    }
    validate(t);
    mark_window_of_view_dirty(strip as usize);
}
fn title_of(win: usize) -> String {
    let map = windows().lock().unwrap();
    // `NSWindowTitleHidden` is 1.
    map.get(&win).filter(|w| w.title_visibility == 0).map_or(String::new(), |w| w.title.clone())
}
extern "C-unwind" fn sv_draw(this: Id, _: Sel, _: CGRect) {
    let Some(c) = context() else { return };
    let b = view_bounds_rect(this as usize).size;
    let win = view(this).map_or(0, |v| v.window);
    let (see_through, mask) = windows().lock().unwrap().get(&win).map_or((false, 0), |w| (w.titlebar_appears_transparent, w.style_mask));
    if !see_through {
        c.gstate.fill_color = semantic("windowBackgroundColor");
        if mask & FULL_SIZE != 0 {
            c.gstate.fill_color[3] = 0.92;
        }
        c.fill_rect(CGRect::new(0.0, 0.0, b.width, b.height));
        c.gstate.fill_color = semantic("separatorColor");
        c.fill_rect(CGRect::new(0.0, b.height - 1.0, b.width, 1.0));
    }
    let title = title_of(win);
    if !title.is_empty() {
        let x = f64::from_bits(props::load(this, "titleAt"));
        CTLine::new(title, CTFont::styled("", 15.0, true), Some(semantic("labelColor"))).draw_at(c, x, b.height * 0.5 + 5.0);
    }
}
extern "C-unwind" fn sv_layout(this: Id, _: Sel) {
    arrange(this);
}
extern "C-unwind" fn flipped(_: Id, _: Sel) -> bool {
    true
}
/// A press on the bare strip takes hold of the window, as a title bar does.
extern "C-unwind" fn sv_down(this: Id, _: Sel, event: Id) {
    send(send(this, "window", &[]), "performWindowDragWithEvent:", &[event as usize]);
}

// ---------------------------------------------------------------- NSToolbar

#[derive(Default)]
struct Items {
    all: Vec<Held>,
    made: bool,
}
fn items<R>(t: Id, f: impl FnOnce(&mut Items) -> R) -> R {
    with::<Items, R>(props::companion::<Items>(t, "items"), f)
}
#[derive(Default)]
struct Sizes(CGSize, CGSize);
fn sizes<R>(i: Id, f: impl FnOnce(&mut Sizes) -> R) -> R {
    with::<Sizes, R>(props::companion::<Sizes>(i, "sizes"), f)
}
/// The item for a name: the app's, or one that every app has.
fn make_item(t: Id, ident: Id, inserted: bool) -> Id {
    let d = props::load(t, "delegate") as Id;
    let n = string(ident).unwrap_or_default();
    let standard = n.starts_with("NSToolbar");
    if responds(d, "toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:") {
        let i = send(d, "toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:", &[t as usize, ident as usize, inserted as usize]);
        if !i.is_null() || !standard {
            return i;
        }
    }
    let known = send(props::load(t, "known") as Id, "objectForKey:", &[ident as usize]);
    if !known.is_null() {
        return known;
    }
    if !standard {
        return NIL;
    }
    let i = objc_autorelease(send(send(class("NSToolbarItem"), "alloc", &[]), "initWithItemIdentifier:", &[ident as usize]));
    if n == "NSToolbarToggleSidebarItem" {
        send(i, "setLabel:", &[text("Sidebar") as usize]);
        send(i, "setNavigational:", &[1]);
        send(i, "setImage:", &[send(class("NSImage"), "imageWithSystemSymbolName:accessibilityDescription:", &[text("sidebar.left") as usize, 0]) as usize]);
        send(i, "setAction:", &[obuntu_abi_objc::selector::intern_sel("toggleSidebar:") as usize]);
    }
    i
}
fn fill(t: Id) {
    if items(t, |i| std::mem::replace(&mut i.made, true)) {
        return;
    }
    let d = props::load(t, "delegate") as Id;
    if !responds(d, "toolbarDefaultItemIdentifiers:") {
        return;
    }
    for n in list(send(d, "toolbarDefaultItemIdentifiers:", &[t as usize])) {
        let i = make_item(t, n, true);
        if !i.is_null() {
            adopt(t, i, usize::MAX);
        }
    }
}
fn adopt(t: Id, i: Id, at: usize) {
    let d = props::load(t, "delegate") as Id;
    let info = send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[i as usize, text("item") as usize]);
    if responds(d, "toolbarWillAddItem:") {
        send(d, "toolbarWillAddItem:", &[send(class("NSNotification"), "notificationWithName:object:userInfo:", &[text("NSToolbarWillAddItemNotification") as usize, t as usize, info as usize]) as usize]);
    }
    notify("NSToolbarWillAddItemNotification", t, info);
    props::store(i, "toolbar", Kind::Assign, t as u64);
    let held = Held::new(i);
    items(t, |x| x.all.insert(at.min(x.all.len()), held));
}
fn redo(t: Id) {
    let s = props::load(t, "strip") as Id;
    if !s.is_null() && props::load(t, "window") != 0 {
        arrange(s);
    }
}
extern "C-unwind" fn tb_init(this: Id, _: Sel, name: Id) -> Id {
    props::store(this, "identifier", Kind::Copy, name as u64);
    this
}
extern "C-unwind" fn tb_items(this: Id, _: Sel) -> Id {
    fill(this);
    array(items(this, |i| i.all.iter().map(Held::get).collect()))
}
extern "C-unwind" fn tb_set_delegate(this: Id, _: Sel, d: Id) {
    props::store(this, "delegate", Kind::Assign, d as u64);
    if items(this, |i| i.all.is_empty()) {
        items(this, |i| i.made = false);
        redo(this);
    }
}
extern "C-unwind" fn tb_insert(this: Id, _: Sel, name: Id, at: isize) {
    fill(this);
    let i = make_item(this, name, true);
    if !i.is_null() {
        adopt(this, i, at.max(0) as usize);
        redo(this);
    }
}
extern "C-unwind" fn tb_remove(this: Id, _: Sel, at: isize) {
    fill(this);
    let gone = items(this, |i| ((at as usize) < i.all.len()).then(|| i.all.remove(at as usize)));
    if let Some(i) = gone {
        props::store(i.get(), "toolbar", Kind::Assign, 0);
        let d = props::load(this, "delegate") as Id;
        if responds(d, "toolbarDidRemoveItem:") {
            let info = send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[i.get() as usize, text("item") as usize]);
            send(d, "toolbarDidRemoveItem:", &[send(class("NSNotification"), "notificationWithName:object:userInfo:", &[text("NSToolbarDidRemoveItemNotification") as usize, this as usize, info as usize]) as usize]);
        }
        redo(this);
    }
}
extern "C-unwind" fn tb_set_visible(this: Id, _: Sel, on: bool) {
    let win = props::load(this, "window") as usize;
    let before = if win != 0 { above_content(win) } else { 0.0 };
    props::store(this, "visible", Kind::Int, on as u64);
    if win != 0 {
        was_set(win, NIL, before);
        props::store(this, "window", Kind::Assign, win as u64);
    }
}
fn validate(t: Id) {
    for i in items(t, |i| i.all.iter().map(Held::get).collect::<Vec<_>>()) {
        if yes(i, "autovalidates") {
            send(i, "validate", &[]);
        }
    }
}
extern "C-unwind" fn tb_validate(this: Id, _: Sel) {
    validate(this);
}
extern "C-unwind" fn tb_customize(_: Id, _: Sel, _: Id) {
    // Which items are shown is the app's to say here.
    crate::extra_classes::beep();
}

// ---------------------------------------------------------------- NSToolbarItem

extern "C-unwind" fn ti_init(this: Id, _: Sel, name: Id) -> Id {
    props::store(this, "itemIdentifier", Kind::Copy, name as u64);
    this
}
/// The split view controller with a sidebar in a controller or those within it.
fn with_sidebar(c: Id) -> Option<Id> {
    if c.is_null() {
        return None;
    }
    if is_a(c, "NSSplitViewController") {
        return Some(c);
    }
    list(send(c, "childViewControllers", &[])).into_iter().find_map(with_sidebar)
}
/// Who an item's action goes to. A sidebar's button finds the sidebar of its window even
/// when what has the keyboard is not inside it.
fn target_of(i: Id, action: usize) -> Id {
    let own = send(i, "target", &[]);
    if !own.is_null() {
        return own;
    }
    let found = crate::appkit_ext::target_for_action(action as *const _);
    if !found.is_null() || unsafe { std::ffi::CStr::from_ptr(action as *const _) } != c"toggleSidebar:" {
        return found;
    }
    let win = props::load(props::load(i, "toolbar") as Id, "window") as Id;
    with_sidebar(send(win, "contentViewController", &[])).unwrap_or(NIL)
}
extern "C-unwind" fn ti_press(this: Id, _: Sel, _: Id) {
    let action = number(this, "action");
    if action != 0 {
        send(crate::app::shared_application(), "sendAction:to:from:", &[action, target_of(this, action) as usize, this as usize]);
    }
    let menu = if responds(this, "menu") { send(this, "menu", &[]) } else { NIL };
    if !menu.is_null() && action == 0 {
        let f = props::load(this, "face") as Id;
        let h = view_bounds_rect(f as usize).size.height;
        crate::menus::open_at(menu, NIL, obuntu_bridge_cg::CGPoint { x: 0.0, y: h + 4.0 }, f, 0.0);
    }
}
extern "C-unwind" fn ti_validate(this: Id, _: Sel) {
    let action = number(this, "action");
    // One with a view of its own looks after itself.
    if action == 0 || !send(this, "view", &[]).is_null() {
        return;
    }
    let target = target_of(this, action);
    let name = unsafe { std::ffi::CStr::from_ptr(action as *const _) }.to_string_lossy().into_owned();
    let mut on = responds(target, &name);
    if on {
        if let Some(m) = ["validateToolbarItem:", "validateUserInterfaceItem:"].into_iter().find(|m| responds(target, m)) {
            on = asks(target, m, &[this as usize]);
        }
    }
    if yes(this, "isEnabled") != on {
        send(this, "setEnabled:", &[on as usize]);
    }
}
extern "C-unwind" fn ti_set_enabled(this: Id, _: Sel, on: bool) {
    props::store(this, "enabled", Kind::Int, on as u64);
    let f = props::load(this, "face") as Id;
    let v = if f.is_null() { send(this, "view", &[]) } else { f };
    if responds(v, "setEnabled:") {
        send(v, "setEnabled:", &[on as usize]);
    }
}
/// Properties whose change is to be seen.
extern "C-unwind" fn ti_set(this: Id, sel: Sel, v: Id) {
    let name = unsafe { std::ffi::CStr::from_ptr(sel) }.to_string_lossy();
    let (key, kind) = match name.as_ref() {
        "setImage:" => ("image", Kind::Strong),
        "setView:" => ("view", Kind::Strong),
        "setLabel:" => ("label", Kind::Copy),
        _ => ("title", Kind::Copy),
    };
    props::store(this, key, kind, v as u64);
    // An item with a view of its own hands its picture on to that.
    let own = send(this, "view", &[]);
    if key == "image" && responds(own, "setImage:") {
        send(own, "setImage:", &[v as usize]);
    }
    let t = props::load(this, "toolbar") as Id;
    if !t.is_null() {
        redo(t);
    }
}
extern "C-unwind" fn ti_least(this: Id, _: Sel) -> CGSize {
    sizes(this, |s| s.0)
}
extern "C-unwind" fn ti_set_least(this: Id, _: Sel, v: CGSize) {
    sizes(this, |s| s.0 = v);
}
extern "C-unwind" fn ti_most(this: Id, _: Sel) -> CGSize {
    sizes(this, |s| s.1)
}
extern "C-unwind" fn ti_set_most(this: Id, _: Sel, v: CGSize) {
    sizes(this, |s| s.1 = v);
}
extern "C-unwind" fn si_field(this: Id, _: Sel) -> Id {
    let there = props::load(this, "searchField") as Id;
    if !there.is_null() {
        return there;
    }
    let f = new("NSSearchField");
    store().lock().unwrap().views.entry(f as usize).or_insert_with(|| ViewState::new(ViewKind::TextField, CGRect::new(0.0, 0.0, 180.0, 28.0)));
    set_view_frame(f, CGRect::new(0.0, 0.0, 180.0, 28.0));
    props::store(this, "searchField", Kind::Strong, f as u64);
    f
}
extern "C-unwind" fn gr_view(this: Id, _: Sel) -> Id {
    let own = props::load(this, "view") as Id;
    let subs = list(props::load(this, "subitems") as Id);
    if !own.is_null() || subs.is_empty() {
        return own;
    }
    // A group is a row of its items.
    let s = send(class("NSStackView"), "stackViewWithViews:", &[array(subs.into_iter().map(face).collect()) as usize]);
    props::store(this, "view", Kind::Strong, s as u64);
    s
}

/// The toolbars of an interface file, with their items.
pub(crate) fn from_nib(archive: &crate::nib::NibArchive<'_>, known: &std::collections::HashMap<usize, Id>) -> std::collections::HashMap<usize, Id> {
    let mut made = std::collections::HashMap::new();
    let words = |i: usize, k: &str| archive.resolve_string_field(i, k).filter(|s| !s.is_empty());
    let flag = |i: usize, k: &str, usual: bool| archive.resolve_bool_field(i, k).unwrap_or(usual) as u64;
    for (i, o) in archive.objects.iter().enumerate() {
        let Some(ident) = words(i, "NSToolbarItemIdentifier").filter(|_| o.class_name.contains("ToolbarItem") || o.class_name.starts_with("NSToolbar") || o.class_name == "NSClassSwapper") else { continue };
        let t = match known.get(&i) {
            Some(&t) if is_a(t, "NSToolbarItem") => t,
            _ => {
                let c = if class(o.class_name).is_null() { "NSToolbarItem" } else { o.class_name };
                let t = new(c);
                made.insert(i, t);
                t
            }
        };
        props::store(t, "itemIdentifier", Kind::Copy, text(&ident) as u64);
        for (k, name) in [("label", "NSToolbarItemLabel"), ("paletteLabel", "NSToolbarItemPaletteLabel"), ("toolTip", "NSToolbarItemToolTip"), ("title", "NSToolbarItemTitle")] {
            if let Some(s) = words(i, name) {
                props::store(t, k, Kind::Copy, text(&s) as u64);
            }
        }
        for (k, name, usual) in [("bordered", "NSToolbarItemBordered", false), ("enabled", "NSToolbarItemEnabled", true), ("autovalidates", "NSToolbarItemAutovalidates", true), ("navigational", "NSToolbarItemNavigational", false)] {
            props::store(t, k, Kind::Int, flag(i, name, usual));
        }
        props::store(t, "tag", Kind::Int, archive.resolve_int_field(i, "NSToolbarItemTag").unwrap_or(0) as u64);
        let image = crate::cells::image_in(archive, known, i, "NSToolbarItemImage");
        if !image.is_null() {
            props::store(t, "image", Kind::Strong, image as u64);
        }
        if let Some(&v) = archive.resolve_obj_field(i, "NSToolbarItemView").and_then(|v| known.get(&v)) {
            props::store(t, "view", Kind::Strong, v as u64);
        }
        if flag(i, "NSToolbarItemIgnoreMinMaxSizes", false) == 0 {
            let size = |k: &str| {
                let n: Vec<f64> = words(i, k).unwrap_or_default().trim_matches(['{', '}']).split(',').filter_map(|n| n.trim().parse().ok()).collect();
                if let [w, h] = n[..] { CGSize { width: w, height: h } } else { CGSize::default() }
            };
            let (a, b) = (size("NSToolbarItemMinSize"), size("NSToolbarItemMaxSize"));
            sizes(t, |s| *s = Sizes(a, b));
        }
    }
    for (i, o) in archive.objects.iter().enumerate().filter(|(_, o)| o.class_name == "NSToolbar") {
        let _ = o;
        let Some(&t) = known.get(&i) else { continue };
        if let Some(n) = words(i, "NSToolbarIdentifier") {
            props::store(t, "identifier", Kind::Copy, text(&n) as u64);
        }
        props::store(t, "displayMode", Kind::Int, archive.resolve_int_field(i, "NSToolbarDisplayMode").unwrap_or(0) as u64);
        let find = |x: usize| made.get(&x).or(known.get(&x)).copied().filter(|&o| is_a(o, "NSToolbarItem"));
        let kept = send(class("NSMutableDictionary"), "dictionary", &[]);
        for x in archive.resolve_obj_field(i, "NSToolbarIBAllowedItems").map(|a| archive.resolve_array_objs(a)).unwrap_or_default().into_iter().filter_map(find) {
            send(kept, "setObject:forKey:", &[x as usize, send(x, "itemIdentifier", &[]) as usize]);
        }
        props::store(t, "known", Kind::Strong, kept as u64);
        for x in archive.resolve_obj_field(i, "NSToolbarIBDefaultItems").map(|a| archive.resolve_array_objs(a)).unwrap_or_default().into_iter().filter_map(find) {
            adopt(t, x, usize::MAX);
        }
        items(t, |i| i.made = !i.all.is_empty());
    }
    made
}

pub fn register() {
    use obuntu_abi_foundation::payload::{override_method, subclass};
    let replace = |c: Id, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    let v = subclass("_ObuntuToolbarView", "NSView");
    replace(v, &[("isFlipped", flipped as P), ("drawRect:", sv_draw as P), ("layout", sv_layout as P), ("mouseDown:", sv_down as P)]);
    let t = class("NSToolbar");
    for (k, kind, usual) in [("identifier", Kind::Copy, 0), ("delegate", Kind::Assign, 0), ("displayMode", Kind::Int, 0), ("sizeMode", Kind::Int, 0), ("allowsUserCustomization", Kind::Int, 0), ("allowsExtensionItems", Kind::Int, 0), ("allowsDisplayModeCustomization", Kind::Int, 0), ("autosavesConfiguration", Kind::Int, 0), ("showsBaselineSeparator", Kind::Int, 1), ("selectedItemIdentifier", Kind::Copy, 0), ("centeredItemIdentifier", Kind::Copy, 0), ("centeredItemIdentifiers", Kind::Copy, 0)] {
        props::property(t as *mut _, k, kind, None, usual);
    }
    props::property(t as *mut _, "visible", Kind::Int, Some("isVisible"), 1);
    replace(t, &[
        ("initWithIdentifier:", tb_init as P),
        ("setDelegate:", tb_set_delegate as P),
        ("setVisible:", tb_set_visible as P),
        ("items", tb_items as P),
        ("visibleItems", tb_items as P),
        ("insertItemWithItemIdentifier:atIndex:", tb_insert as P),
        ("removeItemAtIndex:", tb_remove as P),
        ("validateVisibleItems", tb_validate as P),
        ("runCustomizationPalette:", tb_customize as P),
    ]);
    let i = class("NSToolbarItem");
    for (k, kind, usual) in [("itemIdentifier", Kind::Copy, 0), ("label", Kind::Copy, 0), ("paletteLabel", Kind::Copy, 0), ("toolTip", Kind::Copy, 0), ("title", Kind::Copy, 0), ("image", Kind::Strong, 0), ("view", Kind::Strong, 0), ("target", Kind::Assign, 0), ("action", Kind::Assign, 0), ("tag", Kind::Int, 0), ("autovalidates", Kind::Int, 1), ("visibilityPriority", Kind::Int, 0), ("menuFormRepresentation", Kind::Strong, 0), ("toolbar", Kind::Assign, 0), ("possibleLabels", Kind::Copy, 0), ("style", Kind::Int, 0), ("backgroundTintColor", Kind::Strong, 0)] {
        props::property(i as *mut _, k, kind, None, usual);
    }
    props::bool_is_properties(i as *mut _, &[("enabled", true), ("bordered", false), ("navigational", false), ("hidden", false)]);
    replace(i, &[
        ("initWithItemIdentifier:", ti_init as P),
        ("_obuntuPress:", ti_press as P),
        ("validate", ti_validate as P),
        ("setEnabled:", ti_set_enabled as P),
        ("setImage:", ti_set as P),
        ("setView:", ti_set as P),
        ("setLabel:", ti_set as P),
        ("setTitle:", ti_set as P),
        ("minSize", ti_least as P),
        ("setMinSize:", ti_set_least as P),
        ("maxSize", ti_most as P),
        ("setMaxSize:", ti_set_most as P),
    ]);
    let g = subclass("NSToolbarItemGroup", "NSToolbarItem");
    for (k, kind, usual) in [("subitems", Kind::Copy, 0), ("selectionMode", Kind::Int, 0), ("controlRepresentation", Kind::Int, 0), ("selectedIndex", Kind::Int, u64::MAX)] {
        props::property(g as *mut _, k, kind, None, usual);
    }
    replace(g, &[("view", gr_view as P)]);
    let m = subclass("NSMenuToolbarItem", "NSToolbarItem");
    props::property(m as *mut _, "menu", Kind::Strong, None, 0);
    props::property(m as *mut _, "showsIndicator", Kind::Int, None, 1);
    let s = subclass("NSSearchToolbarItem", "NSToolbarItem");
    props::property(s as *mut _, "resignsFirstResponderWithCancel", Kind::Int, None, 1);
    replace(s, &[("view", si_field as P), ("searchField", si_field as P)]);
    let x = subclass("NSTrackingSeparatorToolbarItem", "NSToolbarItem");
    props::property(x as *mut _, "splitView", Kind::Strong, None, 0);
    props::property(x as *mut _, "dividerIndex", Kind::Int, None, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    extern "C-unwind" fn names(_: Id, _: Sel, _: Id) -> Id {
        array(vec![text("back"), text("NSToolbarFlexibleSpaceItem"), text("add")])
    }
    extern "C-unwind" fn item(_: Id, _: Sel, _: Id, name: Id, _: bool) -> Id {
        if string(name).is_some_and(|n| n.starts_with("NS")) {
            return NIL;
        }
        let i = objc_autorelease(send(send(class("NSToolbarItem"), "alloc", &[]), "initWithItemIdentifier:", &[name as usize]));
        send(i, "setLabel:", &[name as usize]);
        send(i, "setNavigational:", &[string(name).is_some_and(|n| n == "back") as usize]);
        i
    }

    #[test]
    fn a_toolbar_takes_its_own_room() {
        crate::init_appkit_classes();
        let d = obuntu_abi_foundation::payload::subclass("TestToolbar", "NSObject");
        methods(d, &[("toolbarDefaultItemIdentifiers:", names as P), ("toolbar:itemForItemIdentifier:willBeInsertedIntoToolbar:", item as P)]);
        let win = crate::window::create_window("Papers", 400, 300);
        let t = objc_autorelease(send(send(class("NSToolbar"), "alloc", &[]), "initWithIdentifier:", &[text("t") as usize]));
        send(t, "setDelegate:", &[send(send(d, "alloc", &[]), "init", &[]) as usize]);
        send(win, "setToolbar:", &[t as usize]);
        let content = send(win, "contentView", &[]);
        assert_eq!(view(content).unwrap().frame, CGRect::new(0.0, 0.0, 400.0, 300.0), "the content is as large as it was");
        assert_eq!(windows().lock().unwrap()[&(win as usize)].frame.size.height, 352.0);
        let faces: Vec<CGRect> = items(t, |i| i.all.iter().map(Held::get).collect::<Vec<_>>()).into_iter().map(|i| props::load(i, "face") as Id).filter(|f| !f.is_null()).map(|f| view(f).unwrap().frame).collect();
        assert_eq!(faces.len(), 2);
        assert!(faces[0].origin.x == EDGE && faces[1].origin.x + faces[1].size.width > 370.0, "{faces:?}");
        send(t, "setVisible:", &[0]);
        assert_eq!(windows().lock().unwrap()[&(win as usize)].frame.size.height, 300.0);
        assert_eq!(view(content).unwrap().frame.size.height, 300.0);
    }
}
