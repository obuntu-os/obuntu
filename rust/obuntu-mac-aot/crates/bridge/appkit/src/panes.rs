//! Views that share out their room: `NSSplitView` with its controller and items, and
//! `NSTabView` with its own.

use crate::controls::view;
use crate::drawing::{colour, context};
use crate::state::{store, ViewKind, ViewState};
use crate::views::{make_view_with_frame, mark_window_of_view_dirty, set_view_frame, view_add_subview, view_bounds_rect};
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGPoint, CGRect, CTFont, CTLine};

fn number(o: Id, m: &str) -> usize {
    send(o, m, &[]) as usize
}
fn yes(o: Id, m: &str) -> bool {
    asks(o, m, &[])
}
fn semantic(name: &str) -> [f32; 4] {
    colour(send(class("NSColor"), name, &[]))
}
fn real(o: Id, key: &'static str, usual: f64) -> f64 {
    f64::from_bits(props::load_or(o, key, usual.to_bits()))
}
fn delegate(o: Id) -> Id {
    props::load(o, "delegate") as Id
}
fn tell(o: Id, name: &str, message: &str) {
    let d = delegate(o);
    if responds(d, message) {
        send(d, message, &[send(class("NSNotification"), "notificationWithName:object:", &[text(name) as usize, o as usize]) as usize]);
    }
    notify(name, o, NIL);
}
fn new_view(name: &str) -> Id {
    let v = send(send(class(name), "alloc", &[]), "init", &[]);
    store().lock().unwrap().views.entry(v as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::default()));
    objc_autorelease(v)
}

// ---------------------------------------------------------------- NSSplitView

fn panes(s: Id) -> Vec<Id> {
    view(s).map_or(Vec::new(), |v| v.subviews.into_iter().map(|v| v as Id).collect())
}
fn side_by_side(s: Id) -> bool {
    props::load(s, "vertical") != 0
}
fn thickness(s: Id) -> f64 {
    const THICK: usize = 1;
    const PANE: usize = 3;
    match props::load_or(s, "dividerStyle", THICK as u64) as usize {
        THICK => 9.0,
        PANE => 10.0,
        _ => 1.0,
    }
}
fn is_away(p: Id) -> bool {
    view(p).is_none_or(|v| v.hidden)
}
/// The panes in sight, each with where it begins and how long it is.
fn lengths(s: Id) -> Vec<(Id, f64, f64)> {
    let across = side_by_side(s);
    panes(s)
        .into_iter()
        .filter(|p| !is_away(*p))
        .map(|p| {
            let f = view(p).map_or(CGRect::default(), |v| v.frame);
            if across { (p, f.origin.x, f.size.width) } else { (p, f.origin.y, f.size.height) }
        })
        .collect()
}
fn room(s: Id) -> f64 {
    let b = view_bounds_rect(s as usize).size;
    if side_by_side(s) { b.width } else { b.height }
}
/// How short and how long a pane may be: what its item says.
fn limits(p: Id) -> (f64, f64) {
    let i = props::load(p, "splitItem") as Id;
    let bound = |k: &'static str| if i.is_null() { -1.0 } else { real(i, k, -1.0) };
    let (mut least, mut most) = (bound("minimumThickness"), bound("maximumThickness"));
    // What a pane of SwiftUI can use is a limit too, where the app gives none.
    if !i.is_null() && (least < 0.0 || most <= 0.0) && responds(p, "obuntuContentBounds") {
        let b = crate::more_calls::rect_of(p, "obuntuContentBounds");
        let across = side_by_side(send(p, "superview", &[]));
        let own = if across { (b.origin.x, b.size.width) } else { (b.origin.y, b.size.height) };
        if least < 0.0 {
            least = own.0;
        }
        if most <= 0.0 && own.1.is_finite() {
            most = own.1;
        }
    }
    (least.max(0.0), if most > 0.0 { most.max(least) } else { f64::INFINITY })
}
fn holding(s: Id, p: Id) -> f64 {
    let i = props::load(p, "splitItem") as Id;
    if !i.is_null() {
        return real(i, "holdingPriority", 250.0);
    }
    let _ = s;
    real(p, "splitHolding", 250.0)
}
/// Gives the panes these lengths, one after another.
fn put(s: Id, sizes: &[(Id, f64)]) {
    let b = view_bounds_rect(s as usize).size;
    let (across, gap) = (side_by_side(s), thickness(s));
    tell(s, "NSSplitViewWillResizeSubviewsNotification", "splitViewWillResizeSubviews:");
    let mut at = 0.0;
    for &(p, long) in sizes {
        // Panes are placed by the split view, whatever constraints they brought.
        props::store(p, "translatesAutoresizingMaskIntoConstraints", Kind::Int, 1);
        crate::views::change_view_frame(p, if across { CGRect::new(at, 0.0, long, b.height) } else { CGRect::new(0.0, at, b.width, long) });
        at += long + gap;
    }
    tell(s, "NSSplitViewDidResizeSubviewsNotification", "splitViewDidResizeSubviews:");
    mark_window_of_view_dirty(s as usize);
}
/// Shares out what is there: those that hold on least to their size give or take first.
fn adjust(s: Id) {
    let now = lengths(s);
    if now.is_empty() || room(s) <= 1.0 {
        return;
    }
    let whole = (room(s) - thickness(s) * (now.len() - 1) as f64).max(0.0);
    let mut sizes: Vec<(Id, f64)> = now.iter().map(|&(p, _, l)| (p, l.clamp(limits(p).0, limits(p).1))).collect();
    let total: f64 = sizes.iter().map(|s| s.1).sum();
    let mut spare = whole - total;
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by(|&a, &b| holding(s, sizes[a].0).total_cmp(&holding(s, sizes[b].0)));
    let mut i = 0;
    while i < order.len() && spare.abs() > 0.01 {
        let level = holding(s, sizes[order[i]].0);
        let mut same: Vec<usize> = order[i..].iter().copied().take_while(|&k| holding(s, sizes[k].0) == level).collect();
        i += same.len();
        // In proportion to how long they are, until each is at its limit.
        while !same.is_empty() && spare.abs() > 0.01 {
            let sum: f64 = same.iter().map(|&k| sizes[k].1).sum();
            let n = same.len() as f64;
            let give = spare;
            same.retain(|&k| {
                let (p, l) = sizes[k];
                let (low, high) = limits(p);
                let want = l + give * if sum > 0.0 { l / sum } else { 1.0 / n };
                let got = want.clamp(low, high);
                sizes[k].1 = got;
                spare -= got - l;
                (got - want).abs() < 0.01
            });
            if (spare - give).abs() < 0.01 {
                break;
            }
        }
    }
    if spare.abs() > 0.01 {
        // Limits that cannot all be kept give way at the end.
        if let Some(l) = sizes.last_mut() {
            l.1 = (l.1 + spare).max(0.0);
        }
    }
    let same = now.iter().zip(&sizes).all(|(a, b)| (a.2 - b.1).abs() < 0.5) && {
        let mut at = 0.0;
        now.iter().all(|a| {
            let ok = (a.1 - at).abs() < 0.5;
            at += a.2 + thickness(s);
            ok
        })
    };
    let other = |f: CGRect| if side_by_side(s) { f.size.height } else { f.size.width };
    let b = view_bounds_rect(s as usize);
    if !same || now.iter().any(|a| (other(view(a.0).map_or(CGRect::default(), |v| v.frame)) - other(b)).abs() > 0.5) {
        put(s, &sizes);
    }
}
extern "C-unwind" fn sp_adjust(this: Id, _: Sel) {
    adjust(this);
}
extern "C-unwind" fn sp_resize(this: Id, _: Sel, old_w: f64, old_h: f64) {
    let (d, m) = (delegate(this), "splitView:resizeSubviewsWithOldSize:");
    if responds(d, m) {
        let f = class_getMethodImplementation(object_getClass(d), intern_sel(m)) as usize;
        let g: extern "C-unwind" fn(Id, Sel, Id, f64, f64) = unsafe { std::mem::transmute(f) };
        return g(d, intern_sel(m), this, old_w, old_h);
    }
    adjust(this);
}
fn move_divider(s: Id, i: usize, to: f64, by_user: bool) {
    let all = panes(s);
    // Dividers are counted with the panes that are away; those have none in sight.
    let (Some(&a), Some(&b)) = (all.get(i), all.get(i + 1)) else { return };
    let now = lengths(s);
    let find = |p: Id| now.iter().find(|x| x.0 == p).copied();
    let (Some((_, from, la)), Some((_, _, lb))) = (find(a), find(b)) else { return };
    let mut to = to;
    if by_user {
        for (m, up) in [("splitView:constrainMinCoordinate:ofSubviewAt:", true), ("splitView:constrainMaxCoordinate:ofSubviewAt:", false)] {
            let d = delegate(s);
            if responds(d, m) {
                let edge = if up { from } else { from + la + lb };
                let f = class_getMethodImplementation(object_getClass(d), intern_sel(m)) as usize;
                let g: extern "C-unwind" fn(Id, Sel, Id, f64, isize) -> f64 = unsafe { std::mem::transmute(f) };
                let bound = g(d, intern_sel(m), s, edge, i as isize);
                to = if up { to.max(bound) } else { to.min(bound) };
            }
        }
    }
    let ((la0, la1), (lb0, lb1)) = (limits(a), limits(b));
    let both = la + lb;
    let la2 = (to - from).clamp(la0.max(both - lb1), la1.min(both - lb0).max(la0.max(both - lb1))).clamp(0.0, both);
    let sizes: Vec<(Id, f64)> = now.iter().map(|&(p, _, l)| (p, if p == a { la2 } else if p == b { both - la2 } else { l })).collect();
    put(s, &sizes);
}
extern "C-unwind" fn sp_set_position(this: Id, _: Sel, at: f64, i: isize) {
    move_divider(this, i.max(0) as usize, at, false);
}
extern "C-unwind" fn sp_least(this: Id, _: Sel, i: isize) -> f64 {
    lengths(this).get(i as usize).map_or(0.0, |p| p.1 + limits(p.0).0)
}
extern "C-unwind" fn sp_most(this: Id, _: Sel, i: isize) -> f64 {
    let l = lengths(this);
    match (l.get(i as usize), l.get(i as usize + 1)) {
        (Some(a), Some(b)) => a.1 + a.2 + b.2 - limits(b.0).0,
        _ => room(this),
    }
}
extern "C-unwind" fn sp_thickness(this: Id, _: Sel) -> f64 {
    thickness(this)
}
extern "C-unwind" fn sp_away(_: Id, _: Sel, p: Id) -> bool {
    is_away(p)
}
extern "C-unwind" fn sp_set_vertical(this: Id, _: Sel, on: bool) {
    props::store(this, "vertical", Kind::Int, on as u64);
    adjust(this);
}
extern "C-unwind" fn sp_set_style(this: Id, _: Sel, style: usize) {
    props::store(this, "dividerStyle", Kind::Int, style as u64);
    adjust(this);
}
extern "C-unwind" fn sp_set_holding(this: Id, _: Sel, p: f32, i: isize) {
    if let Some(&v) = panes(this).get(i as usize) {
        props::store(v, "splitHolding", Kind::Real, (p as f64).to_bits());
    }
}
extern "C-unwind" fn sp_holding(this: Id, _: Sel, i: isize) -> f32 {
    panes(this).get(i as usize).map_or(250.0, |&p| holding(this, p)) as f32
}
extern "C-unwind" fn sp_panes(this: Id, _: Sel) -> Id {
    array(panes(this))
}
extern "C-unwind" fn sp_add(this: Id, _: Sel, p: Id) {
    view_add_subview(this, p);
    adjust(this);
}
fn place(s: Id, p: Id, i: usize) {
    const BELOW: usize = usize::MAX;
    match panes(s).get(i) {
        Some(&next) => {
            send(s, "addSubview:positioned:relativeTo:", &[p as usize, BELOW, next as usize]);
        }
        None => view_add_subview(s, p),
    }
}
extern "C-unwind" fn sp_insert(this: Id, _: Sel, p: Id, i: isize) {
    place(this, p, i as usize);
    adjust(this);
}
extern "C-unwind" fn sp_remove(this: Id, _: Sel, p: Id) {
    send(p, "removeFromSuperview", &[]);
    adjust(this);
}
extern "C-unwind" fn sp_layout(this: Id, _: Sel) {
    adjust(this);
}
/// Where the dividers are, with the number of the pane before each.
fn dividers(s: Id) -> Vec<(usize, CGRect)> {
    let (all, l) = (panes(s), lengths(s));
    let b = view_bounds_rect(s as usize).size;
    let t = thickness(s);
    l.iter()
        .take(l.len().saturating_sub(1))
        .map(|&(p, at, long)| {
            let i = all.iter().position(|&x| x == p).unwrap_or(0);
            (i, if side_by_side(s) { CGRect::new(at + long, 0.0, t, b.height) } else { CGRect::new(0.0, at + long, b.width, t) })
        })
        .collect()
}
extern "C-unwind" fn sp_draw(this: Id, _: Sel, _: CGRect) {
    let Some(c) = context() else { return };
    let own = props::load(this, "dividerColor") as Id;
    c.gstate.fill_color = if own.is_null() { semantic("separatorColor") } else { colour(own) };
    for (_, r) in dividers(this) {
        // A thick one is bare, with a mark to take hold of in its middle.
        let thin = if side_by_side(this) { r.size.width <= 1.5 } else { r.size.height <= 1.5 };
        if thin {
            c.fill_rect(r);
        } else {
            let (x, y) = (r.origin.x + r.size.width * 0.5, r.origin.y + r.size.height * 0.5);
            c.fill_rounded_rect(CGRect::new(x - 2.5, y - 2.5, 5.0, 5.0), 2.5);
        }
    }
}
/// A divider is easier to take hold of than it is wide.
const NEAR: f64 = 4.0;
fn divider_at(s: Id, p: CGPoint) -> Option<usize> {
    let t = if side_by_side(s) { p.x } else { p.y };
    dividers(s).into_iter().find(|(_, r)| {
        let (a, l) = if side_by_side(s) { (r.origin.x, r.size.width) } else { (r.origin.y, r.size.height) };
        let more = ((NEAR * 2.0 - l) * 0.5).max(0.0);
        t >= a - more && t < a + l + more
    }).map(|d| d.0)
}
extern "C-unwind" fn sp_hit(this: Id, s: Sel, p: CGPoint) -> Id {
    let up = view(this).map_or(0, |v| v.superview);
    let q = crate::views::convert_point(p, up, this as usize);
    let b = view_bounds_rect(this as usize).size;
    let inside = q.x >= 0.0 && q.y >= 0.0 && q.x < b.width && q.y < b.height;
    if inside && !is_away(this) && divider_at(this, q).is_some() {
        return this;
    }
    let f: extern "C-unwind" fn(Id, Sel, CGPoint) -> Id = unsafe { std::mem::transmute(class_getMethodImplementation(class("NSView") as *const _, intern_sel("hitTest:"))) };
    f(this, s, p)
}
extern "C-unwind" fn sp_down(this: Id, _: Sel, event: Id) {
    let p = crate::indicators::pointer(this, event);
    let Some(i) = divider_at(this, p) else { return };
    let Some(r) = dividers(this).into_iter().find(|d| d.0 == i).map(|d| d.1) else { return };
    let (at, t) = if side_by_side(this) { (r.origin.x, p.x) } else { (r.origin.y, p.y) };
    props::store(this, "dragged", Kind::Int, i as u64 + 1);
    props::store(this, "hold", Kind::Real, (t - at).to_bits());
}
extern "C-unwind" fn sp_drag(this: Id, _: Sel, event: Id) {
    let i = props::load(this, "dragged") as usize;
    if i > 0 {
        let p = crate::indicators::pointer(this, event);
        move_divider(this, i - 1, if side_by_side(this) { p.x } else { p.y } - real(this, "hold", 0.0), true);
    }
}
extern "C-unwind" fn sp_up(this: Id, _: Sel, _: Id) {
    props::store(this, "dragged", Kind::Int, 0);
}
extern "C-unwind" fn flipped(_: Id, _: Sel) -> bool {
    true
}

// ---------------------------------------------------------------- Its controller

#[derive(Default)]
struct Items(Vec<Held>);
fn items(c: Id) -> Vec<Id> {
    with::<Items, _>(props::companion::<Items>(c, "items"), |i| i.0.iter().map(Held::get).collect())
}
fn change_items(c: Id, f: impl FnOnce(&mut Vec<Held>)) {
    with::<Items, _>(props::companion::<Items>(c, "items"), |i| f(&mut i.0));
}
fn split_view(c: Id) -> Id {
    let there = props::load(c, "splitView") as Id;
    if !there.is_null() {
        return there;
    }
    let s = new_view("NSSplitView");
    set_view_frame(s, CGRect::new(0.0, 0.0, 800.0, 500.0));
    const THIN: u64 = 2;
    props::store(s, "vertical", Kind::Int, 1);
    props::store(s, "dividerStyle", Kind::Int, THIN);
    props::store(c, "splitView", Kind::Strong, s as u64);
    s
}
extern "C-unwind" fn sc_view(this: Id, _: Sel) -> Id {
    split_view(this)
}
extern "C-unwind" fn sc_set_view(this: Id, _: Sel, s: Id) {
    props::store(this, "splitView", Kind::Strong, s as u64);
}
/// Shows an item's view as a pane, as wide as the item would be.
fn show(c: Id, i: Id) {
    let vc = props::load(i, "viewController") as Id;
    let v = if vc.is_null() { NIL } else { send(vc, "view", &[]) };
    if v.is_null() {
        return;
    }
    let s = split_view(c);
    props::store(v, "splitItem", Kind::Assign, i as u64);
    let at = items(c).iter().position(|&x| x == i).unwrap_or(0);
    let whole = room(s);
    let part = real(i, "preferredThicknessFraction", 0.0);
    let (least, most) = limits(v);
    let now = view(v).map_or(0.0, |v| if side_by_side(s) { v.frame.size.width } else { v.frame.size.height });
    let long = if part > 0.0 { whole * part } else { now }.clamp(least, most);
    let f = view_bounds_rect(s as usize).size;
    set_view_frame(v, if side_by_side(s) { CGRect::new(0.0, 0.0, long, f.height) } else { CGRect::new(0.0, 0.0, f.width, long) });
    send(v, "setHidden:", &[props::load(i, "collapsed") as usize]);
    place(s, v, at);
}
extern "C-unwind" fn sc_load(this: Id, _: Sel) {
    let s = split_view(this);
    send(this, "setView:", &[s as usize]);
    if delegate(s).is_null() {
        props::store(s, "delegate", Kind::Assign, this as u64);
    }
    // They are all there before the room is shared out, so that each has its own size.
    for i in items(this) {
        show(this, i);
    }
    adjust(s);
}
/// Makes a child of a controller, as any controller does.
fn plain_child(this: Id, vc: Id, at: isize) {
    let sel = intern_sel("insertChildViewController:atIndex:");
    let f = obuntu_abi_objc::runtime::class_getMethodImplementation(class("NSViewController") as *const _, sel);
    // SAFETY: the method of the class all controllers come from.
    let f: extern "C-unwind" fn(Id, Sel, Id, isize) = unsafe { std::mem::transmute(f) };
    f(this, sel, vc, at);
}
fn of_controller(all: Vec<Id>, vc: Id) -> bool {
    all.into_iter().any(|i| props::load(i, "viewController") as Id == vc)
}
/// A child is a pane: one that comes without an item is given a plain one.
extern "C-unwind" fn sc_child(this: Id, s: Sel, vc: Id, at: isize) {
    plain_child(this, vc, at);
    if !of_controller(items(this), vc) {
        sc_insert(this, s, send(class("NSSplitViewItem"), "splitViewItemWithViewController:", &[vc as usize]), at);
    }
}
extern "C-unwind" fn sc_add_child(this: Id, s: Sel, vc: Id) {
    let n = list(send(this, "childViewControllers", &[])).len();
    sc_child(this, s, vc, n as isize);
}
extern "C-unwind" fn tc_child(this: Id, s: Sel, vc: Id, at: isize) {
    plain_child(this, vc, at);
    let t = tab_view(this);
    if !of_controller(tabs(t), vc) {
        tb_insert(t, s, send(class("NSTabViewItem"), "tabViewItemWithViewController:", &[vc as usize]), at);
    }
}
extern "C-unwind" fn tc_add_child(this: Id, s: Sel, vc: Id) {
    let n = list(send(this, "childViewControllers", &[])).len();
    tc_child(this, s, vc, n as isize);
}
/// Where a subclass puts the split view in a view of its own, it is made to fill that, and is
/// filled in turn.
extern "C-unwind" fn sc_did_load(this: Id, _: Sel) {
    let (s, v) = (split_view(this), send(this, "view", &[]));
    if v == s || send(s, "superview", &[]) != v {
        return;
    }
    send(s, "setTranslatesAutoresizingMaskIntoConstraints:", &[0]);
    for side in ["leadingAnchor", "trailingAnchor", "topAnchor", "bottomAnchor"] {
        let c = send(send(s, side, &[]), "constraintEqualToAnchor:", &[send(v, side, &[]) as usize]);
        send(c, "setActive:", &[1]);
    }
    if delegate(s).is_null() {
        props::store(s, "delegate", Kind::Assign, this as u64);
    }
    for i in items(this) {
        show(this, i);
    }
    adjust(s);
}
extern "C-unwind" fn sc_items(this: Id, _: Sel) -> Id {
    array(items(this))
}
extern "C-unwind" fn sc_insert(this: Id, _: Sel, i: Id, at: isize) {
    if i.is_null() {
        return;
    }
    let held = Held::new(i);
    change_items(this, |v| v.insert((at.max(0) as usize).min(v.len()), held));
    props::store(i, "ofController", Kind::Assign, this as u64);
    let vc = props::load(i, "viewController") as Id;
    if !vc.is_null() && !list(send(this, "childViewControllers", &[])).contains(&vc) {
        send(this, "addChildViewController:", &[vc as usize]);
    }
    if yes(this, "isViewLoaded") {
        show(this, i);
        adjust(split_view(this));
    }
}
extern "C-unwind" fn sc_add(this: Id, s: Sel, i: Id) {
    let n = items(this).len();
    sc_insert(this, s, i, n as isize);
}
extern "C-unwind" fn sc_remove(this: Id, _: Sel, i: Id) {
    let i = Held::new(i);
    change_items(this, |v| v.retain(|x| x.get() != i.get()));
    let vc = props::load(i.get(), "viewController") as Id;
    if !vc.is_null() {
        if yes(vc, "isViewLoaded") {
            sp_remove(split_view(this), std::ptr::null(), send(vc, "view", &[]));
        }
        send(vc, "removeFromParentViewController", &[]);
    }
}
extern "C-unwind" fn sc_set_items(this: Id, s: Sel, all: Id) {
    items(this).into_iter().for_each(|i| sc_remove(this, s, i));
    list(all).into_iter().for_each(|i| sc_add(this, s, i));
}
extern "C-unwind" fn sc_item_for(this: Id, _: Sel, vc: Id) -> Id {
    items(this).into_iter().find(|&i| props::load(i, "viewController") as Id == vc).unwrap_or(NIL)
}
extern "C-unwind" fn sc_toggle(this: Id, _: Sel, _: Id) {
    const SIDEBAR: usize = 1;
    if let Some(i) = items(this).into_iter().find(|&i| number(i, "behavior") == SIDEBAR) {
        send(i, "setCollapsed:", &[!yes(i, "isCollapsed") as usize]);
    }
}
fn new_item(c: Id, vc: Id, behavior: u64, bounds: Option<(f64, f64)>, holds: f64) -> Id {
    let i = objc_autorelease(send(send(c, "alloc", &[]), "init", &[]));
    props::store(i, "viewController", Kind::Strong, vc as u64);
    props::store(i, "behavior", Kind::Int, behavior);
    props::store(i, "canCollapse", Kind::Int, (behavior != 0) as u64);
    props::store(i, "holdingPriority", Kind::Real, holds.to_bits());
    if let Some((least, most)) = bounds {
        props::store(i, "minimumThickness", Kind::Real, least.to_bits());
        props::store(i, "maximumThickness", Kind::Real, most.to_bits());
    }
    i
}
extern "C-unwind" fn si_new(c: Id, _: Sel, vc: Id) -> Id {
    new_item(c, vc, 0, None, 250.0)
}
extern "C-unwind" fn si_sidebar(c: Id, _: Sel, vc: Id) -> Id {
    new_item(c, vc, 1, Some((140.0, 350.0)), 260.0)
}
extern "C-unwind" fn si_list(c: Id, _: Sel, vc: Id) -> Id {
    new_item(c, vc, 2, Some((190.0, 500.0)), 255.0)
}
extern "C-unwind" fn si_inspector(c: Id, _: Sel, vc: Id) -> Id {
    new_item(c, vc, 3, Some((270.0, 270.0)), 260.0)
}
fn retile(i: Id) {
    let c = props::load(i, "ofController") as Id;
    if !c.is_null() && yes(c, "isViewLoaded") {
        adjust(split_view(c));
    }
}
extern "C-unwind" fn si_set_collapsed(this: Id, _: Sel, on: bool) {
    if (props::load(this, "collapsed") != 0) == on {
        return;
    }
    send(this, "willChangeValueForKey:", &[text("collapsed") as usize]);
    props::store(this, "collapsed", Kind::Int, on as u64);
    let vc = props::load(this, "viewController") as Id;
    if !vc.is_null() && yes(vc, "isViewLoaded") {
        send(send(vc, "view", &[]), "setHidden:", &[on as usize]);
        retile(this);
    }
    send(this, "didChangeValueForKey:", &[text("collapsed") as usize]);
}
extern "C-unwind" fn si_set_least(this: Id, _: Sel, v: f64) {
    props::store(this, "minimumThickness", Kind::Real, v.to_bits());
    retile(this);
}
extern "C-unwind" fn si_set_most(this: Id, _: Sel, v: f64) {
    props::store(this, "maximumThickness", Kind::Real, v.to_bits());
    retile(this);
}
extern "C-unwind" fn si_set_holding(this: Id, _: Sel, p: f32) {
    props::store(this, "holdingPriority", Kind::Real, (p as f64).to_bits());
}
extern "C-unwind" fn si_holding(this: Id, _: Sel) -> f32 {
    real(this, "holdingPriority", 250.0) as f32
}
/// Changes made through it happen at once here.
extern "C-unwind" fn itself(this: Id, _: Sel) -> Id {
    this
}

// ---------------------------------------------------------------- NSTabView

const TABS: f64 = 24.0;
/// `NSTabViewType`: with tabs on top, or without any.
fn has_tabs(t: Id) -> bool {
    const PLAIN: usize = 4;
    number(t, "tabViewType") < PLAIN
}
fn tabs(t: Id) -> Vec<Id> {
    items(t)
}
fn shown_tab(t: Id) -> Id {
    props::load(t, "selectedTabViewItem") as Id
}
fn tab_room(t: Id) -> CGRect {
    let b = view_bounds_rect(t as usize).size;
    let top = if has_tabs(t) { TABS + 6.0 } else { 0.0 };
    CGRect::new(0.0, top, b.width, (b.height - top).max(0.0))
}
fn page(i: Id) -> Id {
    let v = props::load(i, "view") as Id;
    if !v.is_null() {
        return v;
    }
    let vc = props::load(i, "viewController") as Id;
    if !vc.is_null() {
        return send(vc, "view", &[]);
    }
    let v = make_view_with_frame(CGRect::new(0.0, 0.0, 100.0, 100.0));
    props::store(i, "view", Kind::Strong, v as u64);
    v
}
fn turn_to(t: Id, i: Id) {
    let old = shown_tab(t);
    let d = delegate(t);
    if i == old && !i.is_null() && view(page(i)).is_some_and(|v| v.superview == t as usize) {
        return;
    }
    if !i.is_null() && responds(d, "tabView:shouldSelectTabViewItem:") && !asks(d, "tabView:shouldSelectTabViewItem:", &[t as usize, i as usize]) {
        return;
    }
    if !i.is_null() && responds(d, "tabView:willSelectTabViewItem:") {
        send(d, "tabView:willSelectTabViewItem:", &[t as usize, i as usize]);
    }
    if !old.is_null() {
        send(page(old), "removeFromSuperview", &[]);
    }
    props::store(t, "selectedTabViewItem", Kind::Assign, i as u64);
    if !i.is_null() {
        let v = page(i);
        props::store(v, "translatesAutoresizingMaskIntoConstraints", Kind::Int, 1);
        crate::views::change_view_frame(v, tab_room(t));
        view_add_subview(t, v);
        if responds(d, "tabView:didSelectTabViewItem:") {
            send(d, "tabView:didSelectTabViewItem:", &[t as usize, i as usize]);
        }
    }
    mark_window_of_view_dirty(t as usize);
}
extern "C-unwind" fn tb_items(this: Id, _: Sel) -> Id {
    array(tabs(this))
}
extern "C-unwind" fn tb_insert(this: Id, _: Sel, i: Id, at: isize) {
    if i.is_null() {
        return;
    }
    let held = Held::new(i);
    change_items(this, |v| v.insert((at.max(0) as usize).min(v.len()), held));
    props::store(i, "tabView", Kind::Assign, this as u64);
    let d = delegate(this);
    if responds(d, "tabViewDidChangeNumberOfTabViewItems:") {
        send(d, "tabViewDidChangeNumberOfTabViewItems:", &[this as usize]);
    }
    if shown_tab(this).is_null() {
        turn_to(this, i);
    }
}
extern "C-unwind" fn tb_add(this: Id, s: Sel, i: Id) {
    let n = tabs(this).len();
    tb_insert(this, s, i, n as isize);
}
extern "C-unwind" fn tb_remove(this: Id, _: Sel, i: Id) {
    let all = tabs(this);
    let at = all.iter().position(|&x| x == i);
    let next = at.and_then(|n| all.get(n + 1).or(n.checked_sub(1).and_then(|n| all.get(n)))).copied().unwrap_or(NIL);
    if shown_tab(this) == i {
        turn_to(this, next);
    }
    change_items(this, |v| v.retain(|x| x.get() != i));
    mark_window_of_view_dirty(this as usize);
}
extern "C-unwind" fn tb_count(this: Id, _: Sel) -> isize {
    tabs(this).len() as isize
}
extern "C-unwind" fn tb_select(this: Id, _: Sel, i: Id) {
    turn_to(this, i);
}
extern "C-unwind" fn tb_select_at(this: Id, _: Sel, n: isize) {
    if let Some(&i) = tabs(this).get(n as usize) {
        turn_to(this, i);
    }
}
fn named(t: Id, name: Id) -> Option<usize> {
    tabs(t).iter().position(|&i| {
        let own = send(i, "identifier", &[]);
        own == name || !own.is_null() && !name.is_null() && asks(own, "isEqual:", &[name as usize])
    })
}
extern "C-unwind" fn tb_select_named(this: Id, s: Sel, name: Id) {
    if let Some(n) = named(this, name) {
        tb_select_at(this, s, n as isize);
    }
}
extern "C-unwind" fn tb_go(this: Id, sel: Sel, _: Id) {
    let all = tabs(this);
    let now = all.iter().position(|&i| i == shown_tab(this)).unwrap_or(0) as isize;
    let last = all.len() as isize - 1;
    let to = match unsafe { std::ffi::CStr::from_ptr(sel) }.to_bytes() {
        b"selectNextTabViewItem:" => (now + 1).min(last),
        b"selectPreviousTabViewItem:" => (now - 1).max(0),
        b"selectLastTabViewItem:" => last,
        _ => 0,
    };
    tb_select_at(this, sel, to);
}
extern "C-unwind" fn tb_at(this: Id, _: Sel, n: isize) -> Id {
    tabs(this).get(n as usize).copied().unwrap_or(NIL)
}
extern "C-unwind" fn tb_index(this: Id, _: Sel, i: Id) -> isize {
    tabs(this).iter().position(|&x| x == i).map_or(-1, |n| n as isize)
}
extern "C-unwind" fn tb_index_named(this: Id, _: Sel, name: Id) -> isize {
    named(this, name).map_or(-1, |n| n as isize)
}
extern "C-unwind" fn tb_room(this: Id, _: Sel) -> CGRect {
    tab_room(this)
}
extern "C-unwind" fn tb_layout(this: Id, _: Sel) {
    let i = shown_tab(this);
    if !i.is_null() {
        crate::views::change_view_frame(page(i), tab_room(this));
    }
}
extern "C-unwind" fn tb_set_type(this: Id, s: Sel, kind: usize) {
    props::store(this, "tabViewType", Kind::Int, kind as u64);
    tb_layout(this, s);
}
/// Where the title of each tab is: in the middle of the top, next to each other.
fn titles(t: Id) -> Vec<(Id, String, CGRect)> {
    let f = CTFont::styled("", 13.0, false);
    let all: Vec<(Id, String, f64)> = tabs(t).into_iter().map(|i| {
        let l = string(send(i, "label", &[])).unwrap_or_default();
        let w = CTLine::new(&l, f.clone(), None).measure_width() + 24.0;
        (i, l, w)
    }).collect();
    let mut x = ((view_bounds_rect(t as usize).size.width - all.iter().map(|a| a.2).sum::<f64>()) * 0.5).max(0.0);
    all.into_iter().map(|(i, l, w)| {
        let r = CGRect::new(x, 0.0, w, TABS);
        x += w;
        (i, l, r)
    }).collect()
}
extern "C-unwind" fn tb_draw(this: Id, _: Sel, _: CGRect) {
    let Some(c) = context().filter(|_| has_tabs(this)) else { return };
    let all = titles(this);
    let (Some(a), Some(b)) = (all.first(), all.last()) else { return };
    c.gstate.fill_color = semantic("controlColor");
    c.fill_rounded_rect(CGRect::new(a.2.origin.x, 0.0, b.2.origin.x + b.2.size.width - a.2.origin.x, TABS), 6.0);
    let f = CTFont::styled("", 13.0, false);
    for (i, l, r) in &all {
        let on = *i == shown_tab(this);
        if on {
            c.gstate.fill_color = semantic("controlAccentColor");
            c.fill_rounded_rect(CGRect::new(r.origin.x + 1.0, 1.0, r.size.width - 2.0, TABS - 2.0), 5.0);
        }
        CTLine::new(l.as_str(), f.clone(), Some(if on { [1.0; 4] } else { semantic("controlTextColor") })).draw_at(c, r.origin.x + 12.0, TABS * 0.5 + 4.5);
    }
}
extern "C-unwind" fn tb_down(this: Id, _: Sel, event: Id) {
    let p = crate::indicators::pointer(this, event);
    if !has_tabs(this) || p.y > TABS {
        return;
    }
    if let Some((i, ..)) = titles(this).into_iter().find(|t| p.x >= t.2.origin.x && p.x < t.2.origin.x + t.2.size.width) {
        turn_to(this, i);
    }
}
extern "C-unwind" fn ti_init(this: Id, _: Sel, name: Id) -> Id {
    props::store(this, "identifier", Kind::Strong, name as u64);
    this
}
extern "C-unwind" fn ti_with(c: Id, _: Sel, vc: Id) -> Id {
    let i = objc_autorelease(send(send(c, "alloc", &[]), "init", &[]));
    props::store(i, "viewController", Kind::Strong, vc as u64);
    let t = send(vc, "title", &[]);
    if !t.is_null() {
        props::store(i, "label", Kind::Copy, t as u64);
    }
    i
}
extern "C-unwind" fn ti_view(this: Id, _: Sel) -> Id {
    page(this)
}
extern "C-unwind" fn ti_set_view(this: Id, _: Sel, v: Id) {
    let t = props::load(this, "tabView") as Id;
    let on = !t.is_null() && shown_tab(t) == this;
    if on {
        send(page(this), "removeFromSuperview", &[]);
    }
    props::store(this, "view", Kind::Strong, v as u64);
    if on {
        turn_to(t, this);
    }
}
extern "C-unwind" fn ti_state(this: Id, _: Sel) -> usize {
    let t = props::load(this, "tabView") as Id;
    // `NSTabState`: 0 selected, 1 in the background.
    (t.is_null() || shown_tab(t) != this) as usize
}

/// A controller whose tabs are its children.
fn tab_view(c: Id) -> Id {
    let there = props::load(c, "tabView") as Id;
    if !there.is_null() {
        return there;
    }
    let t = new_view("NSTabView");
    set_view_frame(t, CGRect::new(0.0, 0.0, 500.0, 300.0));
    props::store(c, "tabView", Kind::Strong, t as u64);
    props::store(t, "delegate", Kind::Assign, c as u64);
    t
}
extern "C-unwind" fn tc_view(this: Id, _: Sel) -> Id {
    tab_view(this)
}
extern "C-unwind" fn tc_load(this: Id, _: Sel) {
    const UNSPECIFIED: usize = 2;
    let t = tab_view(this);
    // Tabs in the toolbar, or none, leave the view bare.
    if number(this, "tabStyle") >= UNSPECIFIED {
        props::store(t, "tabViewType", Kind::Int, 6);
    }
    send(this, "setView:", &[t as usize]);
}
extern "C-unwind" fn tc_items(this: Id, _: Sel) -> Id {
    array(tabs(tab_view(this)))
}
extern "C-unwind" fn tc_insert(this: Id, s: Sel, i: Id, at: isize) {
    tb_insert(tab_view(this), s, i, at);
    let vc = props::load(i, "viewController") as Id;
    if !vc.is_null() && !list(send(this, "childViewControllers", &[])).contains(&vc) {
        send(this, "insertChildViewController:atIndex:", &[vc as usize, at as usize]);
    }
}
extern "C-unwind" fn tc_add(this: Id, s: Sel, i: Id) {
    let n = tabs(tab_view(this)).len();
    tc_insert(this, s, i, n as isize);
}
extern "C-unwind" fn tc_remove(this: Id, s: Sel, i: Id) {
    tb_remove(tab_view(this), s, i);
    let vc = props::load(i, "viewController") as Id;
    if !vc.is_null() {
        send(vc, "removeFromParentViewController", &[]);
    }
}
/// Another tab view takes over, with the tabs there were unless it has its own.
extern "C-unwind" fn tc_set_view(this: Id, s: Sel, t: Id) {
    let old = Held::new(props::load(this, "tabView") as Id);
    if old.get() == t || t.is_null() {
        return;
    }
    let had: Vec<Held> = if old.get().is_null() { Vec::new() } else { tabs(old.get()).into_iter().map(Held::new).collect() };
    props::store(this, "tabView", Kind::Strong, t as u64);
    if props::load(t, "delegate") == 0 {
        props::store(t, "delegate", Kind::Assign, this as u64);
    }
    if tabs(t).is_empty() {
        for i in &had {
            tb_remove(old.get(), s, i.get());
            tb_add(t, s, i.get());
        }
    }
    if yes(this, "isViewLoaded") && send(this, "view", &[]) == old.get() {
        send(this, "setView:", &[t as usize]);
    }
}
extern "C-unwind" fn tc_set_items(this: Id, s: Sel, all: Id) {
    for i in tabs(tab_view(this)) {
        tc_remove(this, s, i);
    }
    for i in list(all) {
        tc_add(this, s, i);
    }
}
extern "C-unwind" fn tc_index(this: Id, _: Sel) -> isize {
    let t = tab_view(this);
    tb_index(t, std::ptr::null(), shown_tab(t))
}
extern "C-unwind" fn tc_set_index(this: Id, s: Sel, n: isize) {
    tb_select_at(tab_view(this), s, n);
}

/// The pieces of split and tab views in an interface file.
pub(crate) fn from_nib(archive: &crate::nib::NibArchive<'_>, known: &std::collections::HashMap<usize, Id>) -> std::collections::HashMap<usize, Id> {
    let mut made = std::collections::HashMap::new();
    for (&i, &s) in known.iter().filter(|(_, v)| is_a(**v, "NSSplitView")) {
        props::store(s, "vertical", Kind::Int, archive.resolve_bool_field(i, "NSIsVertical").unwrap_or(false) as u64);
        props::store(s, "dividerStyle", Kind::Int, archive.resolve_int_field(i, "NSDividerStyle").unwrap_or(1) as u64);
    }
    for (&i, &o) in known.iter().filter(|(_, v)| is_a(**v, "NSSplitViewItem")) {
        let behavior = archive.resolve_int_field(i, "NSSplitViewItemBehavior").unwrap_or(0) as u64;
        props::store(o, "behavior", Kind::Int, behavior);
        let usual = match behavior {
            1 => (140.0, 350.0, 260.0),
            2 => (190.0, 500.0, 255.0),
            3 => (270.0, 270.0, 260.0),
            _ => (-1.0, -1.0, 250.0),
        };
        for (k, name, usual) in [("minimumThickness", "NSSplitViewItemMinimumThickness", usual.0), ("maximumThickness", "NSSplitViewItemMaximumThickness", usual.1), ("holdingPriority", "NSSplitViewItemHoldingPriority", usual.2)] {
            props::store(o, k, Kind::Real, archive.resolve_real_field(i, name).unwrap_or(usual).to_bits());
        }
        props::store(o, "canCollapse", Kind::Int, archive.resolve_bool_field(i, "NSSplitViewItemCanCollapse").unwrap_or(behavior != 0) as u64);
        props::store(o, "collapsed", Kind::Int, archive.resolve_bool_field(i, "NSSplitViewItemCollapsed").unwrap_or(false) as u64);
    }
    for (&i, &t) in known.iter().filter(|(_, v)| is_a(**v, "NSTabView")) {
        // The kind is in the lowest bits.
        props::store(t, "tabViewType", Kind::Int, (archive.resolve_int_field(i, "NSTvFlags").unwrap_or(0) & 7) as u64);
        let chosen = archive.resolve_obj_field(i, "NSSelectedTabViewItem");
        let mut first = NIL;
        for n in archive.resolve_obj_field(i, "NSTabViewItems").map(|a| archive.resolve_array_objs(a)).unwrap_or_default() {
            let name = archive.resolve_string_field(n, "NSIdentifier").unwrap_or_default();
            let o = objc_autorelease(send(send(class("NSTabViewItem"), "alloc", &[]), "initWithIdentifier:", &[text(&name) as usize]));
            props::store(o, "label", Kind::Copy, text(&archive.resolve_string_field(n, "NSLabel").unwrap_or_default()) as u64);
            if let Some(&v) = archive.resolve_obj_field(n, "NSView").and_then(|v| known.get(&v)) {
                props::store(o, "view", Kind::Strong, v as u64);
            }
            let held = Held::new(o);
            change_items(t, |v| v.push(held));
            props::store(o, "tabView", Kind::Assign, t as u64);
            if Some(n) == chosen {
                first = o;
            }
            made.insert(n, o);
        }
        if !first.is_null() {
            turn_to(t, first);
        }
    }
    made
}

pub fn register() {
    use obuntu_abi_foundation::payload::{override_class_method, override_method, subclass};
    let replace = |c: Id, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    let s = class("NSSplitView");
    props::property(s as *mut _, "vertical", Kind::Int, Some("isVertical"), 0);
    for (k, kind, usual) in [("dividerStyle", Kind::Int, 1), ("arrangesAllSubviews", Kind::Int, 1), ("delegate", Kind::Assign, 0), ("autosaveName", Kind::Copy, 0), ("dividerColor", Kind::Strong, 0)] {
        props::property(s as *mut _, k, kind, None, usual);
    }
    replace(s, &[
        ("isFlipped", flipped as P),
        ("drawRect:", sp_draw as P),
        ("layout", sp_layout as P),
        ("adjustSubviews", sp_adjust as P),
        ("resizeSubviewsWithOldSize:", sp_resize as P),
        ("setVertical:", sp_set_vertical as P),
        ("setDividerStyle:", sp_set_style as P),
        ("dividerThickness", sp_thickness as P),
        ("setPosition:ofDividerAtIndex:", sp_set_position as P),
        ("minPossiblePositionOfDividerAtIndex:", sp_least as P),
        ("maxPossiblePositionOfDividerAtIndex:", sp_most as P),
        ("isSubviewCollapsed:", sp_away as P),
        ("setHoldingPriority:forSubviewAtIndex:", sp_set_holding as P),
        ("holdingPriorityForSubviewAtIndex:", sp_holding as P),
        ("arrangedSubviews", sp_panes as P),
        ("addArrangedSubview:", sp_add as P),
        ("insertArrangedSubview:atIndex:", sp_insert as P),
        ("removeArrangedSubview:", sp_remove as P),
        ("hitTest:", sp_hit as P),
        ("mouseDown:", sp_down as P),
        ("mouseDragged:", sp_drag as P),
        ("mouseUp:", sp_up as P),
    ]);
    let i = class("NSSplitViewItem");
    for (k, kind, usual) in [("viewController", Kind::Strong, 0), ("behavior", Kind::Int, 0), ("canCollapse", Kind::Int, 0), ("springLoaded", Kind::Int, 0), ("allowsFullHeightLayout", Kind::Int, 1), ("titlebarSeparatorStyle", Kind::Int, 0), ("collapseBehavior", Kind::Int, 0), ("canCollapseFromWindowResize", Kind::Int, 1)] {
        props::property(i as *mut _, k, kind, None, usual);
    }
    props::property(i as *mut _, "collapsed", Kind::Int, Some("isCollapsed"), 0);
    for (k, usual) in [("minimumThickness", -1.0f64), ("maximumThickness", -1.0), ("preferredThicknessFraction", -1.0), ("automaticMaximumThickness", -1.0)] {
        props::property(i as *mut _, k, Kind::Real, None, usual.to_bits());
    }
    for (m, f) in [("splitViewItemWithViewController:", si_new as P), ("sidebarWithViewController:", si_sidebar as P), ("contentListWithViewController:", si_list as P), ("inspectorWithViewController:", si_inspector as P)] {
        override_class_method(i as *mut _, m, f);
    }
    replace(i, &[
        ("setCollapsed:", si_set_collapsed as P),
        ("setMinimumThickness:", si_set_least as P),
        ("setMaximumThickness:", si_set_most as P),
        ("setHoldingPriority:", si_set_holding as P),
        ("holdingPriority", si_holding as P),
        ("animator", itself as P),
    ]);
    let c = class("NSSplitViewController");
    props::property(c as *mut _, "minimumThicknessForInlineSidebars", Kind::Real, None, (-1f64).to_bits());
    replace(c, &[
        ("splitView", sc_view as P),
        ("setSplitView:", sc_set_view as P),
        ("loadView", sc_load as P),
        ("viewDidLoad", sc_did_load as P),
        ("addChildViewController:", sc_add_child as P),
        ("insertChildViewController:atIndex:", sc_child as P),
        ("splitViewItems", sc_items as P),
        ("setSplitViewItems:", sc_set_items as P),
        ("addSplitViewItem:", sc_add as P),
        ("insertSplitViewItem:atIndex:", sc_insert as P),
        ("removeSplitViewItem:", sc_remove as P),
        ("splitViewItemForViewController:", sc_item_for as P),
        ("toggleSidebar:", sc_toggle as P),
    ]);
    let t = class("NSTabView");
    for (k, kind, usual) in [("tabViewType", Kind::Int, 0), ("tabPosition", Kind::Int, 1), ("tabViewBorderType", Kind::Int, 0), ("drawsBackground", Kind::Int, 1), ("allowsTruncatedLabels", Kind::Int, 0), ("controlSize", Kind::Int, 0), ("delegate", Kind::Assign, 0), ("selectedTabViewItem", Kind::Assign, 0), ("font", Kind::Strong, 0)] {
        props::property(t as *mut _, k, kind, None, usual);
    }
    replace(t, &[
        ("isFlipped", flipped as P),
        ("drawRect:", tb_draw as P),
        ("layout", tb_layout as P),
        ("mouseDown:", tb_down as P),
        ("setTabViewType:", tb_set_type as P),
        ("contentRect", tb_room as P),
        ("tabViewItems", tb_items as P),
        ("numberOfTabViewItems", tb_count as P),
        ("addTabViewItem:", tb_add as P),
        ("insertTabViewItem:atIndex:", tb_insert as P),
        ("removeTabViewItem:", tb_remove as P),
        ("selectTabViewItem:", tb_select as P),
        ("selectTabViewItemAtIndex:", tb_select_at as P),
        ("selectTabViewItemWithIdentifier:", tb_select_named as P),
        ("selectNextTabViewItem:", tb_go as P),
        ("selectPreviousTabViewItem:", tb_go as P),
        ("selectFirstTabViewItem:", tb_go as P),
        ("selectLastTabViewItem:", tb_go as P),
        ("tabViewItemAtIndex:", tb_at as P),
        ("indexOfTabViewItem:", tb_index as P),
        ("indexOfTabViewItemWithIdentifier:", tb_index_named as P),
    ]);
    let ti = subclass("NSTabViewItem", "NSObject");
    for (k, kind) in [("identifier", Kind::Strong), ("label", Kind::Copy), ("toolTip", Kind::Copy), ("color", Kind::Strong), ("image", Kind::Strong), ("viewController", Kind::Strong), ("tabView", Kind::Assign), ("initialFirstResponder", Kind::Assign)] {
        props::property(ti as *mut _, k, kind, None, 0);
    }
    override_class_method(ti as *mut _, "tabViewItemWithViewController:", ti_with as P);
    replace(ti, &[("initWithIdentifier:", ti_init as P), ("view", ti_view as P), ("setView:", ti_set_view as P), ("tabState", ti_state as P)]);
    let tc = class("NSTabViewController");
    for (k, usual) in [("tabStyle", 0), ("transitionOptions", 0), ("canPropagateSelectedChildViewControllerTitle", 1)] {
        props::property(tc as *mut _, k, Kind::Int, None, usual);
    }
    replace(tc, &[
        ("tabView", tc_view as P),
        ("addChildViewController:", tc_add_child as P),
        ("insertChildViewController:atIndex:", tc_child as P),
        ("setTabView:", tc_set_view as P),
        ("setTabViewItems:", tc_set_items as P),
        ("loadView", tc_load as P),
        ("tabViewItems", tc_items as P),
        ("addTabViewItem:", tc_add as P),
        ("insertTabViewItem:atIndex:", tc_insert as P),
        ("removeTabViewItem:", tc_remove as P),
        ("selectedTabViewItemIndex", tc_index as P),
        ("setSelectedTabViewItemIndex:", tc_set_index as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn long(s: Id) -> Vec<f64> {
        lengths(s).into_iter().map(|p| p.2).collect()
    }

    #[test]
    fn a_child_is_a_pane_or_a_tab() {
        crate::init_appkit_classes();
        let new = |c: &str| objc_autorelease(send(class(c), "new", &[]));
        for (c, all) in [("NSSplitViewController", "splitViewItems"), ("NSTabViewController", "tabViewItems")] {
            let (c, a, b) = (new(c), new("NSViewController"), new("NSViewController"));
            send(a, "setView:", &[new("NSView") as usize]);
            send(b, "setView:", &[new("NSView") as usize]);
            send(c, "addChildViewController:", &[a as usize]);
            send(c, "insertChildViewController:atIndex:", &[b as usize, 0]);
            let order: Vec<Id> = list(send(c, all, &[])).into_iter().map(|i| send(i, "viewController", &[])).collect();
            assert_eq!(order, [b, a]);
            assert_eq!(list(send(c, "childViewControllers", &[])), [b, a]);
        }
    }

    #[test]
    fn panes_share_the_room_and_keep_to_their_limits() {
        crate::init_appkit_classes();
        let c = objc_autorelease(send(send(class("NSSplitViewController"), "alloc", &[]), "init", &[]));
        let vc = |w: f64| {
            let vc = objc_autorelease(send(send(class("NSViewController"), "alloc", &[]), "init", &[]));
            send(vc, "setView:", &[make_view_with_frame(CGRect::new(0.0, 0.0, w, 100.0)) as usize]);
            vc
        };
        let side = send(class("NSSplitViewItem"), "sidebarWithViewController:", &[vc(200.0) as usize]);
        let main = send(class("NSSplitViewItem"), "splitViewItemWithViewController:", &[vc(400.0) as usize]);
        for i in [side, main] {
            send(c, "addSplitViewItem:", &[i as usize]);
        }
        let s = send(c, "view", &[]);
        assert!(is_a(s, "NSSplitView"));
        set_view_frame(s, CGRect::new(0.0, 0.0, 601.0, 100.0));
        assert_eq!(long(s), [200.0, 400.0]);
        set_view_frame(s, CGRect::new(0.0, 0.0, 801.0, 100.0));
        assert_eq!(long(s), [200.0, 600.0], "the sidebar holds on to its size");
        move_divider(s, 0, 50.0, true);
        assert_eq!(long(s), [140.0, 660.0], "it gets no narrower than it may");
        send(c, "toggleSidebar:", &[0]);
        assert_eq!(long(s), [801.0]);
        send(c, "toggleSidebar:", &[0]);
        assert_eq!(long(s), [140.0, 660.0], "and it comes back as it was");
    }

    #[test]
    fn tabs_show_one_page_at_a_time() {
        crate::init_appkit_classes();
        let t = new_view("NSTabView");
        set_view_frame(t, CGRect::new(0.0, 0.0, 300.0, 200.0));
        for n in ["one", "two"] {
            let i = send(send(class("NSTabViewItem"), "alloc", &[]), "initWithIdentifier:", &[text(n) as usize]);
            send(i, "setLabel:", &[text(n) as usize]);
            send(t, "addTabViewItem:", &[i as usize]);
        }
        assert_eq!(panes(t).len(), 1);
        send(t, "selectTabViewItemWithIdentifier:", &[text("two") as usize]);
        assert_eq!(send(t, "indexOfTabViewItem:", &[shown_tab(t) as usize]) as isize, 1);
        assert_eq!((panes(t).len(), view(panes(t)[0]).unwrap().frame), (1, CGRect::new(0.0, 30.0, 300.0, 170.0)));
        send(t, "removeTabViewItem:", &[shown_tab(t) as usize]);
        assert_eq!(send(t, "indexOfTabViewItem:", &[shown_tab(t) as usize]) as isize, 0);
    }
}
