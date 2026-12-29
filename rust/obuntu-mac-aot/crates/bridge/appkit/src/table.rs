//! `NSTableView` and `NSOutlineView`: rows made of the app's own views (or of plain text),
//! only for the part that is in sight, with selection, column titles and, in an outline,
//! rows that open and close.

use crate::controls::view;
use crate::drawing::{colour, context};
use crate::scrolling::visible;
use crate::state::{store, ViewKind, ViewState};
use crate::views::{make_view_with_frame, mark_window_of_view_dirty, set_view_frame, view_add_subview, view_bounds_rect};
use obuntu_abi_foundation::attributed::NSRange;
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGPoint, CGRect, CGSize, CTFont};
use std::collections::{BTreeMap, BTreeSet, HashMap};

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
fn method(o: Id, m: &str) -> usize {
    class_getMethodImplementation(object_getClass(o), intern_sel(m)) as usize
}

/// A row of an outline: what it shows, and how deep it is.
#[derive(Clone)]
struct Node {
    item: Held,
    parent: Held,
    level: usize,
    opens: bool,
    open: bool,
}
#[derive(Default)]
struct Table {
    columns: Vec<Held>,
    /// Where each row begins, and where the last one ends.
    tops: Vec<f64>,
    nodes: Vec<Node>,
    /// The items that are open, wherever they are now.
    open: Vec<Held>,
    rows: BTreeMap<usize, Held>,
    spare: HashMap<String, Vec<Held>>,
    nibs: HashMap<String, Held>,
    chosen: BTreeSet<usize>,
    anchor: usize,
    clicked: Option<(usize, isize)>,
    dragged: BTreeSet<usize>,
    drop: Option<(usize, bool)>,
    loaded: bool,
    updating: usize,
    stale: bool,
    spacing: Option<CGSize>,
}
fn table<R>(t: Id, f: impl FnOnce(&mut Table) -> R) -> R {
    with::<Table, R>(props::companion::<Table>(t, "table"), f)
}
const NONE: usize = usize::MAX;
fn is_outline(t: Id) -> bool {
    is_a(t, "NSOutlineView")
}
fn source(t: Id) -> Id {
    props::load(t, "dataSource") as Id
}
fn delegate(t: Id) -> Id {
    props::load(t, "delegate") as Id
}
fn count(t: Id) -> usize {
    table(t, |t| t.tops.len().saturating_sub(1))
}
fn node(t: Id, row: usize) -> Id {
    table(t, |t| t.nodes.get(row).map_or(NIL, |n| n.item.get()))
}
/// A question to the delegate about a row: the message a table asks, or the one an outline
/// does, which names the item instead.
fn ask(t: Id, plain: &str, outline: &str, row: usize) -> Option<Id> {
    let d = delegate(t);
    let (m, a) = if is_outline(t) { (outline, node(t, row) as usize) } else { (plain, row) };
    responds(d, m).then(|| send(d, m, &[t as usize, a]))
}

// ---------------------------------------------------------------- How rows lie

fn spacing(t: Id) -> CGSize {
    table(t, |t| t.spacing).unwrap_or(CGSize { width: 3.0, height: 2.0 })
}
fn row_height(t: Id, row: usize) -> f64 {
    let usual = real(t, "rowHeight", 17.0);
    let (d, outline) = (delegate(t), is_outline(t));
    let m = if outline { "outlineView:heightOfRowByItem:" } else { "tableView:heightOfRow:" };
    if !responds(d, m) {
        return usual;
    }
    let a = if outline { node(t, row) as u64 } else { row as u64 };
    let h = obuntu_abi_darwin::guest_call::call_c_for_pair(method(d, m), &[d as u64, intern_sel(m) as u64, t as u64, a], &[]).0;
    if h > 0.0 { h } else { usual }
}
fn place(t: Id, n: usize) {
    let gap = spacing(t).height;
    let mut y = 0.0;
    let mut tops = Vec::with_capacity(n + 1);
    for r in 0..n {
        tops.push(y);
        y += row_height(t, r) + gap;
    }
    tops.push(y);
    table(t, |t| t.tops = tops);
}
fn row_rect(t: Id, row: usize) -> CGRect {
    let w = view_bounds_rect(t as usize).size.width;
    let (gap, at) = (spacing(t).height, table(t, |t| t.tops.get(row).copied().zip(t.tops.get(row + 1).copied())));
    at.map_or(CGRect::default(), |(a, b)| CGRect::new(0.0, a, w, (b - a - gap).max(0.0)))
}
fn columns(t: Id) -> Vec<Id> {
    table(t, |t| t.columns.iter().map(Held::get).collect())
}
/// Where the visible columns are: which, their left and their width.
fn across(t: Id) -> Vec<(usize, Id, f64, f64)> {
    let gap = spacing(t).width;
    let mut x = edge(t);
    columns(t)
        .into_iter()
        .enumerate()
        .filter(|(_, c)| !yes(*c, "isHidden"))
        .map(|(i, c)| {
            let w = real(c, "width", 100.0);
            let at = (i, c, x + gap * 0.5, w);
            x += w + gap;
            at
        })
        .collect()
}
/// Rows of the newer styles stand in from the sides.
fn edge(t: Id) -> f64 {
    const INSET: usize = 2;
    const SOURCE_LIST: usize = 3;
    if matches!(number(t, "style"), INSET | SOURCE_LIST) { 10.0 } else { 0.0 }
}
/// Gives the columns the width there is, as the table's resizing style says.
fn stretch(t: Id) {
    const NEVER: usize = 0;
    const UNIFORM: usize = 1;
    const LAST: usize = 4;
    const FIRST: usize = 5;
    let how = number(t, "columnAutoresizingStyle");
    let all = across(t);
    let room = crate::controls::view(t).map_or(0.0, |v| v.frame.size.width);
    if how == NEVER || all.is_empty() || room <= 0.0 {
        return;
    }
    let used: f64 = all.iter().map(|c| c.3 + spacing(t).width).sum::<f64>() + 2.0 * edge(t);
    let mut spare = room - used;
    if spare.abs() < 0.5 {
        return;
    }
    let order: Vec<Id> = match how {
        LAST => vec![all[all.len() - 1].1],
        FIRST => vec![all[0].1],
        UNIFORM => all.iter().map(|c| c.1).collect(),
        // One after another, from the last on.
        _ => all.iter().rev().map(|c| c.1).collect(),
    };
    let share = if how == UNIFORM { spare / order.len() as f64 } else { spare };
    for c in order {
        let w = real(c, "width", 100.0);
        let new = (w + if how == UNIFORM { share } else { spare }).clamp(real(c, "minWidth", 10.0), real(c, "maxWidth", 1e7).max(real(c, "minWidth", 10.0)));
        props::store(c, "width", Kind::Real, new.to_bits());
        spare -= new - w;
        if how != UNIFORM && spare.abs() < 0.5 {
            break;
        }
    }
}
/// The table is as tall as its rows, and no smaller than what it is seen through.
fn fit(t: Id) {
    let Some(v) = view(t) else { return };
    let up = view(v.superview as Id).filter(|_| is_a(v.superview as Id, "NSClipView")).map_or(CGSize::default(), |c| c.frame.size);
    let tall = table(t, |t| t.tops.last().copied().unwrap_or(0.0)).max(up.height);
    let wide = if up.width > 0.0 { up.width.max(if number(t, "columnAutoresizingStyle") == 0 { across(t).last().map_or(0.0, |c| c.2 + c.3) } else { 0.0 }) } else { v.frame.size.width };
    if (tall - v.frame.size.height).abs() > 0.5 || (wide - v.frame.size.width).abs() > 0.5 {
        set_view_frame(t, CGRect { origin: v.frame.origin, size: CGSize { width: wide, height: tall } });
    }
    stretch(t);
    header(t);
}

// ---------------------------------------------------------------- Loading

fn children(t: Id, item: Id) -> usize {
    let s = source(t);
    if responds(s, "outlineView:numberOfChildrenOfItem:") { send(s, "outlineView:numberOfChildrenOfItem:", &[t as usize, item as usize]) as isize as usize } else { 0 }
}
fn is_same(a: Id, b: Id) -> bool {
    a == b || !a.is_null() && !b.is_null() && asks(a, "isEqual:", &[b as usize])
}
/// The rows of an item's children, and of theirs where they are open.
fn below(t: Id, item: Id, level: usize, out: &mut Vec<Node>) {
    let s = source(t);
    const DEEPEST: usize = 64;
    if level > DEEPEST {
        return;
    }
    for i in 0..children(t, item) {
        let c = send(s, "outlineView:child:ofItem:", &[t as usize, i, item as usize]);
        if c.is_null() {
            continue;
        }
        let opens = asks(s, "outlineView:isItemExpandable:", &[t as usize, c as usize]);
        let open = opens && table(t, |t| t.open.iter().any(|o| is_same(o.get(), c)));
        out.push(Node { item: Held::new(c), parent: Held::new(item), level, opens, open });
        if open {
            below(t, c, level + 1, out);
        }
    }
}
fn put_away(t: Id) {
    let rows: Vec<(usize, Held)> = table(t, |t| std::mem::take(&mut t.rows).into_iter().collect());
    for (r, v) in rows {
        retire(t, v.get(), r);
    }
}
/// A row that is out of sight: its views are kept for the next ones that need such.
fn retire(t: Id, row: Id, n: usize) {
    let d = delegate(t);
    let m = if is_outline(t) { "outlineView:didRemoveRowView:forRow:" } else { "tableView:didRemoveRowView:forRow:" };
    if responds(d, m) {
        send(d, m, &[t as usize, row as usize, n]);
    }
    let keep = |v: Id| {
        let name = string(send(v, "identifier", &[])).unwrap_or_default();
        if !name.is_empty() {
            let v = Held::new(v);
            table(t, |t| {
                const MOST: usize = 64;
                let spare = t.spare.entry(name).or_default();
                if spare.len() < MOST {
                    spare.push(v);
                }
            });
        }
    };
    let row_ = Held::new(row);
    for c in list(send(row, "subviews", &[])) {
        let c = Held::new(c);
        send(c.get(), "removeFromSuperview", &[]);
        keep(c.get());
    }
    send(row, "removeFromSuperview", &[]);
    keep(row_.get());
}
fn reload(t: Id) {
    put_away(t);
    let n = if is_outline(t) {
        let mut nodes = Vec::new();
        if !source(t).is_null() {
            below(t, NIL, 0, &mut nodes);
        }
        let n = nodes.len();
        table(t, |t| t.nodes = nodes);
        n
    } else if let Some(all) = crate::bindings::rows(t) {
        all.len()
    } else if responds(source(t), "numberOfRowsInTableView:") {
        (send(source(t), "numberOfRowsInTableView:", &[t as usize]) as isize).max(0) as usize
    } else {
        0
    };
    place(t, n);
    let lost = table(t, |t| {
        t.loaded = true;
        t.stale = false;
        let before = t.chosen.len();
        t.chosen.retain(|&r| r < n);
        t.chosen.len() != before
    });
    fit(t);
    fill(t);
    if lost {
        selection_changed(t);
    }
    mark_window_of_view_dirty(t as usize);
}
fn ensure(t: Id) {
    if !table(t, |t| t.loaded) && !source(t).is_null() {
        table(t, |t| t.loaded = true);
        reload(t);
    }
}

/// Makes the views of the rows in sight, and puts the others away.
fn fill(t: Id) {
    if table(t, |t| t.updating > 0) {
        return table(t, |t| t.stale = true);
    }
    let n = count(t);
    let seen = visible(t);
    // A little more than is seen, so that scrolling finds them there.
    const MORE: f64 = 60.0;
    let (top, foot) = (seen.origin.y - MORE, seen.origin.y + seen.size.height + MORE);
    let wanted = if seen.size.height <= 0.0 { 0..0 } else { table(t, |t| t.tops.partition_point(|&y| y <= top).saturating_sub(1).min(n)..t.tops.partition_point(|&y| y < foot).min(n)) };
    let gone: Vec<(usize, Held)> = table(t, |t| {
        let out: Vec<usize> = t.rows.keys().copied().filter(|r| !wanted.contains(r)).collect();
        out.into_iter().filter_map(|r| t.rows.remove(&r).map(|v| (r, v))).collect()
    });
    for (r, v) in gone {
        retire(t, v.get(), r);
    }
    for r in wanted {
        if table(t, |t| !t.rows.contains_key(&r)) {
            make_row(t, r);
        }
        lay(t, r);
    }
}
/// Puts a row and its cells where they go.
fn lay(t: Id, r: usize) {
    let Some(v) = table(t, |t| t.rows.get(&r).map(Held::get)) else { return };
    let f = row_rect(t, r);
    set_view_frame(v, f);
    let group = props::load(v, "groupRowStyle") != 0;
    for (i, c, x, w) in across(t) {
        let cell = cell_of(v, i);
        if cell.is_null() {
            continue;
        }
        let (mut x, mut w) = (x, w);
        if group {
            (x, w) = (edge(t), f.size.width - 2.0 * edge(t));
        } else if is_outline(t) && c == outline_column(t) {
            let by = indent(t, r);
            (x, w) = (x + by, (w - by).max(0.0));
        }
        crate::views::change_view_frame(cell, CGRect::new(x, 0.0, w, f.size.height));
    }
}
fn cell_of(row: Id, column: usize) -> Id {
    list(send(row, "subviews", &[])).into_iter().find(|&c| props::load_or(c, "tableColumn", u64::MAX) == column as u64).unwrap_or(NIL)
}
fn make_row(t: Id, r: usize) {
    let group = ask(t, "tableView:isGroupRow:", "outlineView:isGroupItem:", r).is_some_and(|g| g as usize & 0xff != 0);
    let own = ask(t, "tableView:rowViewForRow:", "outlineView:rowViewForItem:", r).unwrap_or(NIL);
    let row = if own.is_null() {
        let v = objc_autorelease(send(send(class("NSTableRowView"), "alloc", &[]), "init", &[]));
        store().lock().unwrap().views.entry(v as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::default()));
        v
    } else {
        own
    };
    let chosen = table(t, |t| t.chosen.contains(&r));
    props::store(row, "groupRowStyle", Kind::Int, group as u64);
    props::store(row, "ofTable", Kind::Assign, t as u64);
    props::store(row, "row", Kind::Int, r as u64);
    set_view_frame(row, row_rect(t, r));
    table(t, |t| t.rows.insert(r, Held::new(row)));
    view_add_subview(t, row);
    for (i, c, x, w) in across(t) {
        // A row that is a title of others has one cell, over all of it.
        let c_asked = if group { NIL } else { c };
        let cell = cell(t, c_asked, r, CGRect::new(x, 0.0, w, row_rect(t, r).size.height));
        if !cell.is_null() {
            props::store(cell, "tableColumn", Kind::Int, i as u64);
            view_add_subview(row, cell);
        }
        if group {
            break;
        }
    }
    show_chosen(t, row, chosen);
    let d = delegate(t);
    let m = if is_outline(t) { "outlineView:didAddRowView:forRow:" } else { "tableView:didAddRowView:forRow:" };
    if responds(d, m) {
        send(d, m, &[t as usize, row as usize, r]);
    }
}
/// The view for a cell: the app's, or its value as text.
fn cell(t: Id, column: Id, r: usize, room: CGRect) -> Id {
    let (d, s, outline) = (delegate(t), source(t), is_outline(t));
    let value = |o: Id| {
        let m = if outline { "outlineView:objectValueForTableColumn:byItem:" } else { "tableView:objectValueForTableColumn:row:" };
        if let Some(v) = crate::bindings::cell_value(t, column, r) {
            return v;
        }
        if responds(o, m) { send(o, m, &[t as usize, column as usize, if outline { node(t, r) as usize } else { r }]) } else { NIL }
    };
    let m = if outline { "outlineView:viewForTableColumn:item:" } else { "tableView:viewForTableColumn:row:" };
    if responds(d, m) {
        let v = send(d, m, &[t as usize, column as usize, if outline { node(t, r) as usize } else { r }]);
        if !v.is_null() && is_a(v, "NSTableCellView") {
            let o = value(s);
            if !o.is_null() {
                send(v, "setObjectValue:", &[o as usize]);
            }
        }
        return v;
    }
    let v = value(s);
    if v.is_null() {
        return NIL;
    }
    // A table of cells rather than views: each is text here, or a tick.
    let words = if is_a(v, "NSString") || is_a(v, "NSAttributedString") { v } else { send(v, "description", &[]) };
    let l = send(class("NSTextField"), "labelWithString:", &[text("") as usize]);
    send(l, if is_a(words, "NSAttributedString") { "setAttributedStringValue:" } else { "setStringValue:" }, &[words as usize]);
    const TAIL: usize = 4;
    send(l, "setLineBreakMode:", &[TAIL]);
    let h = make_view_with_frame(room);
    set_view_frame(l, CGRect::new(0.0, ((room.size.height - 16.0) * 0.5).max(0.0), room.size.width, 16.0));
    const WIDTH_AND_MARGINS: usize = 2 | 8 | 32;
    send(l, "setAutoresizingMask:", &[WIDTH_AND_MARGINS]);
    view_add_subview(h, l);
    h
}

// ---------------------------------------------------------------- Selection

fn is_active(t: Id) -> bool {
    let w = send(t, "window", &[]);
    if w.is_null() || !yes(w, "isKeyWindow") {
        return false;
    }
    let mut r = send(w, "firstResponder", &[]) as usize;
    while r != 0 && r != t as usize {
        r = view(r as Id).map_or(0, |v| v.superview);
    }
    r != 0
}
fn show_chosen(t: Id, row: Id, chosen: bool) {
    let active = chosen && is_active(t);
    if yes(row, "isSelected") != chosen {
        send(row, "setSelected:", &[chosen as usize]);
    }
    if yes(row, "isEmphasized") != active {
        send(row, "setEmphasized:", &[active as usize]);
    }
    const EMPHASIZED: usize = 1;
    let style = if active { EMPHASIZED } else { 0 };
    for c in list(send(row, "subviews", &[])) {
        if responds(c, "setBackgroundStyle:") {
            send(c, "setBackgroundStyle:", &[style]);
        }
    }
    mark_window_of_view_dirty(row as usize);
}
fn show_selection(t: Id) {
    let rows: Vec<(usize, Id, bool)> = table(t, |t| t.rows.iter().map(|(&r, v)| (r, v.get(), t.chosen.contains(&r))).collect());
    rows.into_iter().for_each(|(_, v, on)| show_chosen(t, v, on));
}
fn selection_changed(t: Id) {
    let (name, message) = if is_outline(t) { ("NSOutlineViewSelectionDidChangeNotification", "outlineViewSelectionDidChange:") } else { ("NSTableViewSelectionDidChangeNotification", "tableViewSelectionDidChange:") };
    tell(t, name, message, NIL);
}
fn tell(t: Id, name: &str, message: &str, item: Id) {
    let info = if item.is_null() { NIL } else { send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[item as usize, text("NSObject") as usize]) };
    let d = delegate(t);
    if responds(d, message) {
        send(d, message, &[send(class("NSNotification"), "notificationWithName:object:userInfo:", &[text(name) as usize, t as usize, info as usize]) as usize]);
    }
    notify(name, t, info);
}
fn index_set(rows: &BTreeSet<usize>) -> Id {
    let s = send(class("NSMutableIndexSet"), "indexSet", &[]);
    rows.iter().for_each(|&r| {
        send(s, "addIndex:", &[r]);
    });
    s
}
fn indexes(s: Id) -> BTreeSet<usize> {
    let mut out = BTreeSet::new();
    if s.is_null() {
        return out;
    }
    let mut i = number(s, "firstIndex");
    while i != NOT_FOUND {
        out.insert(i);
        i = send(s, "indexGreaterThanIndex:", &[i]) as usize;
    }
    out
}
fn may_choose(t: Id, r: usize) -> bool {
    ask(t, "tableView:shouldSelectRow:", "outlineView:shouldSelectItem:", r).is_none_or(|a| a as usize & 0xff != 0)
}
/// Chooses rows as someone does with the pointer or the keys: the app may object.
fn choose(t: Id, wanted: BTreeSet<usize>, by_user: bool) {
    let old = table(t, |t| t.chosen.clone());
    let mut new = wanted;
    let d = delegate(t);
    if by_user {
        let m = if is_outline(t) { "outlineView:selectionIndexesForProposedSelection:" } else { "tableView:selectionIndexesForProposedSelection:" };
        if responds(d, m) {
            new = indexes(send(d, m, &[t as usize, index_set(&new) as usize]));
        } else {
            new.retain(|&r| old.contains(&r) || may_choose(t, r));
        }
        if new.is_empty() && !yes(t, "allowsEmptySelection") {
            return;
        }
        let m = if is_outline(t) { "selectionShouldChangeInOutlineView:" } else { "selectionShouldChangeInTableView:" };
        if new != old && responds(d, m) && !asks(d, m, &[t as usize]) {
            return;
        }
    }
    let n = count(t);
    new.retain(|&r| r < n);
    if new != old {
        table(t, |t| t.chosen = new);
        show_selection(t);
        selection_changed(t);
    }
}
fn show_row(t: Id, r: usize) {
    if r < count(t) {
        let f: extern "C-unwind" fn(Id, Sel, CGRect) -> bool = unsafe { std::mem::transmute(method(t, "scrollRectToVisible:")) };
        f(t, intern_sel("scrollRectToVisible:"), row_rect(t, r));
    }
}
fn row_at(t: Id, p: CGPoint) -> usize {
    if p.y < 0.0 {
        return NONE;
    }
    let r = table(t, |t| t.tops.partition_point(|&y| y <= p.y));
    if r == 0 || r > count(t) { NONE } else { r - 1 }
}
fn column_at(t: Id, x: f64) -> isize {
    across(t).iter().find(|c| x >= c.2 && x < c.2 + c.3).map_or(-1, |c| c.0 as isize)
}

// ---------------------------------------------------------------- Pointer and keys

const SHIFT: usize = 1 << 17;
const COMMAND: usize = 1 << 20;
extern "C-unwind" fn tv_down(this: Id, _: Sel, event: Id) {
    let p = crate::indicators::pointer(this, event);
    let r = row_at(this, p);
    let w = send(this, "window", &[]);
    if yes(this, "acceptsFirstResponder") && !is_active(this) {
        send(w, "makeFirstResponder:", &[this as usize]);
    }
    if r != NONE && is_outline(this) && over_triangle(this, r, p) {
        return toggle(this, r, number(event, "modifierFlags") & (1 << 19) != 0);
    }
    let column = column_at(this, p.x);
    table(this, |t| t.clicked = Some((r, column)));
    props::store(this, "pressedX", Kind::Real, p.x.to_bits());
    props::store(this, "pressedY", Kind::Real, p.y.to_bits());
    if r == NONE {
        if yes(this, "allowsEmptySelection") {
            choose(this, BTreeSet::new(), true);
        }
        return;
    }
    let (chosen, anchor) = table(this, |t| (t.chosen.clone(), t.anchor));
    let (flags, many) = (number(event, "modifierFlags"), yes(this, "allowsMultipleSelection"));
    let mut new = chosen.clone();
    if many && flags & SHIFT != 0 && !chosen.is_empty() {
        new = (anchor.min(r)..=anchor.max(r)).collect();
    } else {
        if flags & COMMAND != 0 {
            if !new.remove(&r) {
                if !many {
                    new.clear();
                }
                new.insert(r);
            }
        } else if !(chosen.len() > 1 && chosen.contains(&r)) {
            new = BTreeSet::from([r]);
        }
        table(this, |t| t.anchor = r);
    }
    choose(this, new, true);
}
extern "C-unwind" fn tv_up(this: Id, _: Sel, event: Id) {
    let r = row_at(this, crate::indicators::pointer(this, event));
    let Some((down, _)) = table(this, |t| t.clicked) else { return };
    if down != r {
        return;
    }
    // One of several that were chosen is chosen alone when it is let go of.
    if r != NONE && number(event, "modifierFlags") & (SHIFT | COMMAND) == 0 && table(this, |t| t.chosen.len() > 1) {
        choose(this, BTreeSet::from([r]), true);
    }
    let twice = props::load(this, "doubleAction");
    let action = if number(event, "clickCount") == 2 && twice != 0 { twice as usize } else { number(this, "action") };
    crate::bindings::changed(this);
    if number(event, "clickCount") == 2 {
        crate::bindings::perform(this, "doubleClickTarget", "doubleClickArgument");
    }
    if action != 0 {
        send(this, "sendAction:to:", &[action, number(this, "target")]);
    }
    table(this, |t| t.clicked = None);
}
/// The rows that were pressed are taken along, if the app has something to give for them.
extern "C-unwind" fn tv_drag(this: Id, _: Sel, event: Id) {
    let p = crate::indicators::pointer(this, event);
    let from = CGPoint { x: real(this, "pressedX", 0.0), y: real(this, "pressedY", 0.0) };
    let Some((r, _)) = table(this, |t| t.clicked).filter(|c| c.0 != NONE) else { return };
    if !crate::dragging::far(from, p) {
        return;
    }
    let chosen = table(this, |t| t.chosen.clone());
    let rows = if chosen.contains(&r) { chosen } else { BTreeSet::from([r]) };
    let (s, outline) = (source(this), is_outline(this));
    let m = if outline { "outlineView:pasteboardWriterForItem:" } else { "tableView:pasteboardWriterForRow:" };
    if responds(s, m) {
        let mut items = Vec::new();
        for &r in &rows {
            let w = send(s, m, &[this as usize, if outline { node(this, r) as usize } else { r }]);
            if !w.is_null() {
                items.push(crate::dragging::item_for(w, row_view(this, r, true), this));
            }
        }
        if !items.is_empty() {
            table(this, |t| t.clicked = None);
            table(this, |t| t.dragged = rows);
            crate::dragging::begin(this, array(items), event, this);
        }
        return;
    }
    let (m, what) = if outline { ("outlineView:writeItems:toPasteboard:", array(rows.iter().map(|&r| node(this, r)).collect())) } else { ("tableView:writeRowsWithIndexes:toPasteboard:", index_set(&rows)) };
    if responds(s, m) && asks(s, m, &[this as usize, what as usize, crate::dragging::fresh_board() as usize]) {
        let shown: Vec<Id> = rows.iter().map(|&r| row_view(this, r, true)).collect();
        table(this, |t| t.clicked = None);
        table(this, |t| t.dragged = rows);
        crate::dragging::begin_written(this, &shown, event, this);
    }
}
// What a table says as the source of a drag, some of it for the app.
extern "C-unwind" fn tv_drag_mask(this: Id, _: Sel, _session: Id, inside: usize) -> usize {
    if inside != 0 { props::load_or(this, "dragMaskInside", crate::dragging::EVERY as u64) as usize } else { props::load(this, "dragMaskOutside") as usize }
}
extern "C-unwind" fn tv_set_drag_mask(this: Id, _: Sel, mask: usize, inside: bool) {
    props::store(this, if inside { "dragMaskInside" } else { "dragMaskOutside" }, Kind::Int, mask as u64);
}
fn tell_drag(t: Id, m: [&str; 2], ints: &[u64], p: CGPoint) {
    let s = source(t);
    let m = m[is_outline(t) as usize];
    if responds(s, m) {
        let mut all = vec![s as u64, intern_sel(m) as u64, t as u64];
        all.extend(ints);
        obuntu_abi_darwin::guest_call::call_c_fp(method(s, m), &all, &[p.x, p.y]);
    }
}
extern "C-unwind" fn tv_drag_begins(this: Id, _: Sel, session: Id, p: CGPoint) {
    let rows = table(this, |t| t.dragged.clone());
    let what = if is_outline(this) { array(rows.iter().map(|&r| node(this, r)).collect()) } else { index_set(&rows) };
    tell_drag(this, ["tableView:draggingSession:willBeginAtPoint:forRowIndexes:", "outlineView:draggingSession:willBeginAtPoint:forItems:"], &[session as u64, what as u64], p);
}
extern "C-unwind" fn tv_drag_ends(this: Id, _: Sel, session: Id, p: CGPoint, does: usize) {
    tell_drag(this, ["tableView:draggingSession:endedAtPoint:operation:", "outlineView:draggingSession:endedAtPoint:operation:"], &[session as u64, does as u64], p);
}

/// Where something would be dropped: a row, and whether on it or before it.
fn drop_at(t: Id, p: CGPoint) -> (usize, bool) {
    let n = count(t);
    let r = row_at(t, p);
    if r == NONE {
        return (n, false);
    }
    let f = row_rect(t, r);
    let part = (p.y - f.origin.y) / f.size.height.max(1.0);
    match part {
        x if x < 0.25 => (r, false),
        x if x > 0.75 => (r + 1, false),
        _ => (r, true),
    }
}
/// The same in an outline: the item it goes in, and before which of what is in it; none is on it.
fn drop_in(t: Id, (r, on): (usize, bool)) -> (Id, isize) {
    if on {
        return (node(t, r), -1);
    }
    let nodes = table(t, |t| t.nodes.clone());
    // Before a row is among those it is with; after the last is the end of all.
    let parent = nodes.get(r).map_or(NIL, |n| n.parent.get());
    (parent, nodes[..r.min(nodes.len())].iter().filter(|n| is_same(n.parent.get(), parent)).count() as isize)
}
fn row_of_drop(t: Id, item: Id, child: isize) -> (usize, bool) {
    let nodes = table(t, |t| t.nodes.clone());
    if child < 0 {
        return nodes.iter().position(|n| is_same(n.item.get(), item)).map_or((nodes.len(), false), |r| (r, true));
    }
    let mut with_it = nodes.iter().enumerate().filter(|(_, n)| is_same(n.parent.get(), item));
    match with_it.nth(child as usize) {
        Some((r, _)) => (r, false),
        // Past the last of them is past all that is in it.
        None => {
            let from = nodes.iter().position(|n| is_same(n.item.get(), item));
            let level = from.map_or(-1, |r| nodes[r].level as isize);
            let end = from.map_or(0, |r| r + 1);
            (nodes[end..].iter().position(|n| n.level as isize <= level).map_or(nodes.len(), |i| end + i), false)
        }
    }
}
fn show_drop(t: Id, at: Option<(usize, bool)>) {
    let Some((r, on)) = at else { return crate::dragging::mark(t, None) };
    let (n, w) = (count(t), view_bounds_rect(t as usize).size.width);
    let place = if on && r < n {
        row_rect(t, r)
    } else {
        let y = if r < n { row_rect(t, r).origin.y } else { table(t, |t| t.tops.last().copied().unwrap_or(0.0)) };
        let x = if is_outline(t) && r < n { indent(t, r) } else { 0.0 };
        CGRect::new(x, (y - 2.0).max(0.0), (w - x).max(0.0), 2.0)
    };
    crate::dragging::mark(t, Some((place, on && r < n)));
}
extern "C-unwind" fn tv_drop_over(this: Id, _: Sel, info: Id) -> usize {
    ensure(this);
    let at = drop_at(this, crate::dragging::place_in(info, this));
    let s = source(this);
    let (outline, m) = (is_outline(this), if is_outline(this) { "outlineView:validateDrop:proposedItem:proposedChildIndex:" } else { "tableView:validateDrop:proposedRow:proposedDropOperation:" });
    if !responds(s, m) {
        return 0;
    }
    table(this, |t| t.drop = Some(at));
    let (a, b) = if outline {
        let (item, child) = drop_in(this, at);
        (item as usize, child as usize)
    } else {
        (at.0, !at.1 as usize)
    };
    // The app may have it go elsewhere, with `setDropRow:dropOperation:`.
    let does = five(s, m, [this as u64, info as u64, a as u64, b as u64]) as usize;
    let at = table(this, |t| t.drop);
    show_drop(this, at.filter(|_| does != 0));
    does
}
/// A message with four arguments or more, the last of which may be numbers.
fn five(o: Id, m: &str, a: [u64; 4]) -> u64 {
    obuntu_abi_darwin::guest_call::call_c(method(o, m), &[o as u64, intern_sel(m) as u64, a[0], a[1], a[2], a[3]])
}
extern "C-unwind" fn tv_drop_leaves(this: Id, _: Sel, _: Id) {
    table(this, |t| t.drop = None);
    show_drop(this, None);
}
extern "C-unwind" fn tv_drop(this: Id, _: Sel, info: Id) -> bool {
    let at = table(this, |t| t.drop.take());
    show_drop(this, None);
    let (Some(at), s) = (at, source(this)) else { return false };
    if is_outline(this) {
        let m = "outlineView:acceptDrop:item:childIndex:";
        let (item, child) = drop_in(this, at);
        return responds(s, m) && five(s, m, [this as u64, info as u64, item as u64, child as u64]) & 0xff != 0;
    }
    let m = "tableView:acceptDrop:row:dropOperation:";
    responds(s, m) && five(s, m, [this as u64, info as u64, at.0 as u64, !at.1 as u64]) & 0xff != 0
}
extern "C-unwind" fn tv_set_drop(this: Id, _: Sel, r: isize, how: usize) {
    // No row is all of the table, which is after its last.
    let r = if r < 0 { count(this) } else { r as usize };
    table(this, |t| t.drop = Some((r, how == 0)));
}
extern "C-unwind" fn ov_set_drop(this: Id, _: Sel, item: Id, child: isize) {
    let at = row_of_drop(this, item, child);
    table(this, |t| t.drop = Some(at));
}
/// The row a menu is for is the one under the pointer.
extern "C-unwind" fn tv_menu(this: Id, _: Sel, event: Id) -> Id {
    let p = crate::indicators::pointer(this, event);
    let at = (row_at(this, p), column_at(this, p.x));
    table(this, |t| t.clicked = Some(at));
    send(this, "menu", &[])
}
fn go(t: Id, to: isize, extend: bool) {
    let n = count(t) as isize;
    if n == 0 {
        return;
    }
    let (chosen, anchor) = table(t, |t| (t.chosen.clone(), t.anchor));
    let from = if chosen.is_empty() { if to > 0 { -1 } else { n } } else if to < 0 { if extend && chosen.last() != Some(&anchor) { *chosen.last().unwrap() as isize } else { *chosen.first().unwrap() as isize } } else if extend && chosen.first() != Some(&anchor) { *chosen.first().unwrap() as isize } else { *chosen.last().unwrap() as isize };
    let mut r = (from + to).clamp(0, n - 1);
    let way = to.signum();
    while (0..n).contains(&r) && !may_choose(t, r as usize) {
        r += way;
    }
    if !(0..n).contains(&r) {
        return;
    }
    let r = r as usize;
    let new = if extend && yes(t, "allowsMultipleSelection") && !chosen.is_empty() { (anchor.min(r)..=anchor.max(r)).collect() } else { BTreeSet::from([r]) };
    if !extend {
        table(t, |t| t.anchor = r);
    }
    choose(t, new, true);
    show_row(t, r);
}
extern "C-unwind" fn tv_key(this: Id, _: Sel, event: Id) {
    let typed = string(send(event, "characters", &[])).unwrap_or_default();
    let flags = number(event, "modifierFlags");
    const OTHERS: usize = 1 << 18 | 1 << 20;
    // Letters go to the row that begins with them.
    if flags & OTHERS == 0 && yes(this, "allowsTypeSelect") && typed.chars().next().is_some_and(char::is_alphanumeric) {
        return find_typed(this, &typed);
    }
    send(this, "interpretKeyEvents:", &[array(vec![event]) as usize]);
}
fn words_in(v: Id) -> String {
    if is_a(v, "NSTextField") {
        return string(send(v, "stringValue", &[])).unwrap_or_default();
    }
    list(send(v, "subviews", &[])).into_iter().map(words_in).find(|w| !w.is_empty()).unwrap_or_default()
}
fn find_typed(t: Id, typed: &str) {
    use std::time::{Duration, Instant};
    static TYPED: std::sync::Mutex<Option<(Instant, String)>> = std::sync::Mutex::new(None);
    let key = {
        let mut k = TYPED.lock().unwrap();
        let before = k.take().filter(|(at, _)| at.elapsed() < Duration::from_secs(1)).map_or(String::new(), |k| k.1);
        let key = before + &typed.to_lowercase();
        *k = Some((Instant::now(), key.clone()));
        key
    };
    let n = count(t);
    let from = table(t, |t| t.chosen.first().copied().unwrap_or(0));
    for i in 0..n {
        let r = (from + i + if key.chars().count() == 1 { 1 } else { 0 }) % n;
        let own = ask_words(t, r);
        let said = if own.is_empty() { words_in(row_view(t, r, false)) } else { own };
        if said.to_lowercase().starts_with(&key) && may_choose(t, r) {
            table(t, |t| t.anchor = r);
            choose(t, BTreeSet::from([r]), true);
            return show_row(t, r);
        }
    }
}
fn ask_words(t: Id, r: usize) -> String {
    let d = delegate(t);
    let (m, a) = if is_outline(t) { ("outlineView:typeSelectStringForTableColumn:item:", node(t, r) as usize) } else { ("tableView:typeSelectStringForTableColumn:row:", r) };
    if !responds(d, m) {
        return String::new();
    }
    columns(t).into_iter().filter_map(|c| string(send(d, m, &[t as usize, c as usize, a]))).find(|s| !s.is_empty()).unwrap_or_default()
}
extern "C-unwind" fn tv_up_row(this: Id, _: Sel, _: Id) {
    go(this, -1, false);
}
extern "C-unwind" fn tv_down_row(this: Id, _: Sel, _: Id) {
    go(this, 1, false);
}
extern "C-unwind" fn tv_up_more(this: Id, _: Sel, _: Id) {
    go(this, -1, true);
}
extern "C-unwind" fn tv_down_more(this: Id, _: Sel, _: Id) {
    go(this, 1, true);
}
extern "C-unwind" fn tv_first_row(this: Id, _: Sel, _: Id) {
    go(this, -(count(this) as isize), false);
}
extern "C-unwind" fn tv_last_row(this: Id, _: Sel, _: Id) {
    go(this, count(this) as isize, false);
}
extern "C-unwind" fn tv_enter(this: Id, _: Sel, _: Id) {
    let twice = props::load(this, "doubleAction");
    if twice != 0 {
        send(this, "sendAction:to:", &[twice as usize, number(this, "target")]);
    }
}
extern "C-unwind" fn tv_yes(_: Id, _: Sel) -> bool {
    true
}
extern "C-unwind" fn tv_focus(this: Id, _: Sel) -> bool {
    show_later(this);
    true
}
/// The window changes who has the keys after asking; the rows show it once that is done.
fn show_later(t: Id) {
    extern "C" fn now(t: Id) {
        pooled(|| show_selection(t));
        obuntu_abi_objc::dispatch::objc_release(t);
    }
    use obuntu_abi_darwin::sync::{dispatch_after_f, dispatch_get_main_queue, dispatch_time};
    objc_retain(t);
    dispatch_after_f(dispatch_time(0, 1_000_000), dispatch_get_main_queue(), t, now);
}

// ---------------------------------------------------------------- Outlines

const TRIANGLE: f64 = 16.0;
fn outline_column(t: Id) -> Id {
    let own = props::load(t, "outlineTableColumn") as Id;
    if own.is_null() { columns(t).into_iter().find(|c| !yes(*c, "isHidden")).unwrap_or(NIL) } else { own }
}
/// How far a row's first cell stands in: by its depth, and past its triangle.
fn indent(t: Id, r: usize) -> f64 {
    let level = table(t, |t| t.nodes.get(r).map_or(0, |n| n.level));
    level as f64 * real(t, "indentationPerLevel", 16.0) + TRIANGLE
}
fn triangle(t: Id, r: usize) -> CGRect {
    let Some((_, _, x, _)) = across(t).into_iter().find(|c| c.1 == outline_column(t)) else { return CGRect::default() };
    let f = row_rect(t, r);
    CGRect::new(x + indent(t, r) - TRIANGLE, f.origin.y, TRIANGLE, f.size.height)
}
fn over_triangle(t: Id, r: usize, p: CGPoint) -> bool {
    let b = triangle(t, r);
    has_triangle(t, r) && p.x >= b.origin.x - 2.0 && p.x < b.origin.x + b.size.width
}
fn has_triangle(t: Id, r: usize) -> bool {
    let Some(n) = table(t, |t| t.nodes.get(r).cloned()) else { return false };
    let (d, m) = (delegate(t), "outlineView:shouldShowOutlineCellForItem:");
    n.opens && (!responds(d, m) || asks(d, m, &[t as usize, n.item.get() as usize]))
}
fn toggle(t: Id, r: usize, all: bool) {
    let Some(n) = table(t, |t| t.nodes.get(r).cloned()) else { return };
    if n.open { close(t, n.item.get(), all) } else { open(t, n.item.get(), all) }
}
fn find(t: Id, item: Id) -> usize {
    table(t, |t| t.nodes.iter().map(|n| n.item.get()).collect::<Vec<_>>()).into_iter().position(|i| is_same(i, item)).unwrap_or(NONE)
}
/// Rebuilds the rows with what is chosen still chosen, by its item.
fn again(t: Id) {
    let chosen: Vec<Held> = table(t, |t| t.chosen.iter().filter_map(|&r| t.nodes.get(r).map(|n| n.item.clone())).collect());
    let before = chosen.len();
    table(t, |t| t.chosen.clear());
    reload(t);
    let now: BTreeSet<usize> = chosen.iter().map(|i| find(t, i.get())).filter(|&r| r != NONE).collect();
    let lost = now.len() != before;
    table(t, |t| t.chosen = now);
    show_selection(t);
    if lost {
        selection_changed(t);
    }
}
fn open(t: Id, item: Id, all: bool) {
    let (d, m) = (delegate(t), "outlineView:shouldExpandItem:");
    if !item.is_null() && !asks(source(t), "outlineView:isItemExpandable:", &[t as usize, item as usize]) || responds(d, m) && !item.is_null() && !asks(d, m, &[t as usize, item as usize]) {
        return;
    }
    let known = table(t, |t| t.open.iter().map(Held::get).collect::<Vec<_>>());
    let is_open = item.is_null() || known.iter().any(|&o| is_same(o, item));
    if !is_open {
        tell(t, "NSOutlineViewItemWillExpandNotification", "outlineViewItemWillExpand:", item);
        table(t, |t| t.open.push(Held::new(item)));
    }
    if all {
        for i in 0..children(t, item) {
            let c = send(source(t), "outlineView:child:ofItem:", &[t as usize, i, item as usize]);
            if asks(source(t), "outlineView:isItemExpandable:", &[t as usize, c as usize]) {
                open(t, c, true);
            }
        }
    }
    if !is_open {
        again(t);
        tell(t, "NSOutlineViewItemDidExpandNotification", "outlineViewItemDidExpand:", item);
    }
}
fn close(t: Id, item: Id, all: bool) {
    let (d, m) = (delegate(t), "outlineView:shouldCollapseItem:");
    if responds(d, m) && !item.is_null() && !asks(d, m, &[t as usize, item as usize]) {
        return;
    }
    if all {
        for i in 0..children(t, item) {
            let c = send(source(t), "outlineView:child:ofItem:", &[t as usize, i, item as usize]);
            if table(t, |t| t.open.iter().map(Held::get).collect::<Vec<_>>()).into_iter().any(|o| is_same(o, c)) {
                close(t, c, true);
            }
        }
    }
    let known: Vec<Id> = table(t, |t| t.open.iter().map(Held::get).collect());
    let Some(i) = known.iter().position(|&o| is_same(o, item)) else { return };
    tell(t, "NSOutlineViewItemWillCollapseNotification", "outlineViewItemWillCollapse:", item);
    table(t, |t| drop(t.open.remove(i)));
    again(t);
    tell(t, "NSOutlineViewItemDidCollapseNotification", "outlineViewItemDidCollapse:", item);
}
extern "C-unwind" fn ov_open(this: Id, _: Sel, item: Id) {
    ensure(this);
    open(this, item, false);
}
extern "C-unwind" fn ov_open_all(this: Id, _: Sel, item: Id, all: bool) {
    ensure(this);
    open(this, item, all);
}
extern "C-unwind" fn ov_close(this: Id, _: Sel, item: Id) {
    close(this, item, false);
}
extern "C-unwind" fn ov_close_all(this: Id, _: Sel, item: Id, all: bool) {
    close(this, item, all);
}
extern "C-unwind" fn ov_is_open(this: Id, _: Sel, item: Id) -> bool {
    let known: Vec<Id> = table(this, |t| t.open.iter().map(Held::get).collect());
    known.into_iter().any(|o| is_same(o, item))
}
extern "C-unwind" fn ov_opens(this: Id, _: Sel, item: Id) -> bool {
    asks(source(this), "outlineView:isItemExpandable:", &[this as usize, item as usize])
}
extern "C-unwind" fn ov_item(this: Id, _: Sel, r: isize) -> Id {
    ensure(this);
    node(this, r as usize)
}
extern "C-unwind" fn ov_row(this: Id, _: Sel, item: Id) -> isize {
    ensure(this);
    if item.is_null() { -1 } else { find(this, item) as isize }
}
extern "C-unwind" fn ov_parent(this: Id, _: Sel, item: Id) -> Id {
    let r = find(this, item);
    table(this, |t| t.nodes.get(r).map_or(NIL, |n| n.parent.get()))
}
extern "C-unwind" fn ov_child(this: Id, _: Sel, i: isize, item: Id) -> Id {
    send(source(this), "outlineView:child:ofItem:", &[this as usize, i as usize, item as usize])
}
extern "C-unwind" fn ov_children(this: Id, _: Sel, item: Id) -> isize {
    children(this, item) as isize
}
extern "C-unwind" fn ov_child_index(this: Id, _: Sel, item: Id) -> isize {
    let parent = ov_parent(this, std::ptr::null(), item);
    (0..children(this, parent)).position(|i| is_same(ov_child(this, std::ptr::null(), i as isize, parent), item)).map_or(-1, |i| i as isize)
}
extern "C-unwind" fn ov_level(this: Id, _: Sel, item: Id) -> isize {
    let r = find(this, item);
    table(this, |t| t.nodes.get(r).map_or(-1, |n| n.level as isize))
}
extern "C-unwind" fn ov_level_row(this: Id, _: Sel, r: isize) -> isize {
    table(this, |t| t.nodes.get(r as usize).map_or(-1, |n| n.level as isize))
}
extern "C-unwind" fn ov_reload(this: Id, _: Sel, _item: Id) {
    again(this);
}
extern "C-unwind" fn ov_reload_all(this: Id, _: Sel, _item: Id, _all: bool) {
    again(this);
}
extern "C-unwind" fn ov_changed(this: Id, _: Sel, _: Id, _: Id, _: usize) {
    changed(this);
}
extern "C-unwind" fn ov_moved(this: Id, _: Sel, _: isize, _: Id, _: isize, _: Id) {
    changed(this);
}
extern "C-unwind" fn ov_triangle(this: Id, _: Sel, r: isize) -> CGRect {
    if has_triangle(this, r as usize) { triangle(this, r as usize) } else { CGRect::default() }
}
extern "C-unwind" fn ov_left(this: Id, _: Sel, _: Id) {
    let Some(r) = table(this, |t| t.chosen.first().copied()) else { return };
    let Some(n) = table(this, |t| t.nodes.get(r).cloned()) else { return };
    if n.open {
        return close(this, n.item.get(), false);
    }
    let up = find(this, n.parent.get());
    if up != NONE && !n.parent.get().is_null() {
        choose(this, BTreeSet::from([up]), true);
        show_row(this, up);
    }
}
extern "C-unwind" fn ov_right(this: Id, _: Sel, _: Id) {
    let Some(r) = table(this, |t| t.chosen.first().copied()) else { return };
    let Some(n) = table(this, |t| t.nodes.get(r).cloned()) else { return };
    if n.opens && !n.open { open(this, n.item.get(), false) } else if n.open { go(this, 1, false) }
}

// ---------------------------------------------------------------- What apps tell a table

/// Rows came, went or moved: they are read anew, at once or when the updates are over.
fn changed(t: Id) {
    if table(t, |t| {
        t.stale = true;
        t.updating > 0
    }) {
        return;
    }
    if is_outline(t) { again(t) } else { reload(t) }
}
extern "C-unwind" fn tv_reload(this: Id, _: Sel) {
    if is_outline(this) { again(this) } else { reload(this) }
}
extern "C-unwind" fn tv_reload_some(this: Id, _: Sel, rows: Id, _columns: Id) {
    for r in indexes(rows) {
        if let Some(v) = table(this, |t| t.rows.remove(&r)) {
            retire(this, v.get(), r);
        }
    }
    fill(this);
}
extern "C-unwind" fn tv_heights(this: Id, _: Sel, _rows: Id) {
    let n = count(this);
    place(this, n);
    fit(this);
    fill(this);
}
extern "C-unwind" fn tv_begin(this: Id, _: Sel) {
    table(this, |t| t.updating += 1);
}
extern "C-unwind" fn tv_end(this: Id, _: Sel) {
    if table(this, |t| {
        t.updating = t.updating.saturating_sub(1);
        t.updating == 0 && t.stale
    }) {
        changed(this);
    }
}
/// Choice goes along with rows that are put in or taken out.
fn shift(t: Id, added: &BTreeSet<usize>, gone: &BTreeSet<usize>) {
    table(t, |t| {
        let mut new = BTreeSet::new();
        for &r in t.chosen.iter().filter(|r| !gone.contains(r)) {
            let mut at = r - gone.range(..r).count();
            for &a in added {
                if a <= at {
                    at += 1;
                }
            }
            new.insert(at);
        }
        t.chosen = new;
    });
}
extern "C-unwind" fn tv_insert(this: Id, _: Sel, rows: Id, _how: usize) {
    shift(this, &indexes(rows), &BTreeSet::new());
    changed(this);
}
extern "C-unwind" fn tv_remove(this: Id, _: Sel, rows: Id, _how: usize) {
    shift(this, &BTreeSet::new(), &indexes(rows));
    changed(this);
}
extern "C-unwind" fn tv_move(this: Id, _: Sel, from: isize, to: isize) {
    let held = table(this, |t| t.chosen.contains(&(from as usize)));
    shift(this, &BTreeSet::new(), &BTreeSet::from([from as usize]));
    shift(this, &BTreeSet::from([to as usize]), &BTreeSet::new());
    if held {
        table(this, |t| t.chosen.insert(to as usize));
    }
    changed(this);
}
extern "C-unwind" fn tv_set_source(this: Id, _: Sel, s: Id) {
    props::store(this, "dataSource", Kind::Assign, s as u64);
    table(this, |t| t.loaded = false);
    if !s.is_null() {
        load_later(this);
    }
}
extern "C-unwind" fn tv_set_delegate(this: Id, _: Sel, d: Id) {
    props::store(this, "delegate", Kind::Assign, d as u64);
    table(this, |t| t.loaded = false);
    load_later(this);
}
/// A table loads when it is first needed, after the app has set all of it up.
fn load_later(t: Id) {
    send(t, "setNeedsLayout:", &[1]);
    mark_window_of_view_dirty(t as usize);
}
extern "C-unwind" fn tv_layout(this: Id, _: Sel) {
    ensure(this);
    fit(this);
    fill(this);
}
/// What is seen of a table moved.
pub(crate) fn scrolled(document: Id) {
    if is_a(document, "NSTableView") && table(document, |t| t.loaded) {
        fill(document);
    }
}
/// A table is as wide as what it is seen through.
pub(crate) fn seen_through_resized(document: Id) {
    if is_a(document, "NSTableView") && table(document, |t| t.loaded) {
        fit(document);
        fill(document);
    }
}
extern "C-unwind" fn tv_rows(this: Id, _: Sel) -> isize {
    ensure(this);
    count(this) as isize
}
extern "C-unwind" fn tv_columns(this: Id, _: Sel) -> Id {
    array(columns(this))
}
extern "C-unwind" fn tv_column_count(this: Id, _: Sel) -> isize {
    table(this, |t| t.columns.len() as isize)
}
extern "C-unwind" fn tv_add_column(this: Id, _: Sel, c: Id) {
    if c.is_null() {
        return;
    }
    table(this, |t| t.columns.push(Held::new(c)));
    props::store(c, "tableView", Kind::Assign, this as u64);
    columns_changed(this);
}
extern "C-unwind" fn tv_remove_column(this: Id, _: Sel, c: Id) {
    table(this, |t| t.columns.retain(|x| x.get() != c));
    props::store(c, "tableView", Kind::Assign, 0);
    columns_changed(this);
}
fn columns_changed(t: Id) {
    if table(t, |t| t.loaded) {
        put_away(t);
        fit(t);
        fill(t);
    }
}
extern "C-unwind" fn tv_column_named(this: Id, _: Sel, name: Id) -> isize {
    columns(this).into_iter().position(|c| is_same(send(c, "identifier", &[]), name)).map_or(-1, |i| i as isize)
}
extern "C-unwind" fn tv_column_with(this: Id, _: Sel, name: Id) -> Id {
    columns(this).into_iter().find(|&c| is_same(send(c, "identifier", &[]), name)).unwrap_or(NIL)
}
extern "C-unwind" fn tv_spacing(this: Id, _: Sel) -> CGSize {
    spacing(this)
}
extern "C-unwind" fn tv_set_spacing(this: Id, _: Sel, s: CGSize) {
    table(this, |t| t.spacing = Some(s));
    if table(this, |t| t.loaded) {
        tv_heights(this, std::ptr::null(), NIL);
    }
}
extern "C-unwind" fn tv_height(this: Id, _: Sel) -> f64 {
    real(this, "rowHeight", 17.0)
}
extern "C-unwind" fn tv_set_height(this: Id, _: Sel, h: f64) {
    props::store(this, "rowHeight", Kind::Real, h.to_bits());
    if table(this, |t| t.loaded) {
        tv_heights(this, std::ptr::null(), NIL);
    }
}
extern "C-unwind" fn tv_row_at(this: Id, _: Sel, p: CGPoint) -> isize {
    row_at(this, p) as isize
}
extern "C-unwind" fn tv_column_at(this: Id, _: Sel, p: CGPoint) -> isize {
    column_at(this, p.x)
}
extern "C-unwind" fn tv_row_rect(this: Id, _: Sel, r: isize) -> CGRect {
    ensure(this);
    row_rect(this, r as usize)
}
extern "C-unwind" fn tv_column_rect(this: Id, _: Sel, i: isize) -> CGRect {
    let h = view_bounds_rect(this as usize).size.height;
    across(this).into_iter().find(|c| c.0 as isize == i).map_or(CGRect::default(), |c| CGRect::new(c.2, 0.0, c.3, h))
}
extern "C-unwind" fn tv_cell_rect(this: Id, s: Sel, i: isize, r: isize) -> CGRect {
    let (c, f) = (tv_column_rect(this, s, i), row_rect(this, r as usize));
    let by = if is_outline(this) && columns(this).get(i as usize) == Some(&outline_column(this)) { indent(this, r as usize) } else { 0.0 };
    CGRect::new(c.origin.x + by, f.origin.y, (c.size.width - by).max(0.0), f.size.height)
}
extern "C-unwind" fn tv_rows_in(this: Id, _: Sel, r: CGRect) -> NSRange {
    ensure(this);
    let n = count(this);
    let (a, b) = table(this, |t| (t.tops.partition_point(|&y| y <= r.origin.y).saturating_sub(1), t.tops.partition_point(|&y| y < r.origin.y + r.size.height).min(n)));
    NSRange { location: a.min(n), length: b.saturating_sub(a.min(n)) }
}
fn row_view(t: Id, r: usize, make: bool) -> Id {
    ensure(t);
    let known = table(t, |t| t.rows.get(&r).map(Held::get));
    match known {
        Some(v) => v,
        None if make && r < count(t) => {
            make_row(t, r);
            lay(t, r);
            table(t, |t| t.rows.get(&r).map_or(NIL, Held::get))
        }
        None => NIL,
    }
}
extern "C-unwind" fn tv_row_view(this: Id, _: Sel, r: isize, make: bool) -> Id {
    row_view(this, r as usize, make)
}
extern "C-unwind" fn tv_view_at(this: Id, _: Sel, c: isize, r: isize, make: bool) -> Id {
    let v = row_view(this, r as usize, make);
    if v.is_null() { NIL } else { cell_of(v, c as usize) }
}
fn within(t: Id, v: Id) -> Option<(usize, Id)> {
    let mut cell = NIL;
    let mut v = v as usize;
    while v != 0 && v != t as usize {
        if is_a(v as Id, "NSTableRowView") && props::load(v as Id, "ofTable") == t as u64 {
            return table(t, |t| t.rows.iter().find(|(_, r)| r.get() as usize == v).map(|(&r, _)| (r, cell)));
        }
        cell = v as Id;
        v = view(v as Id).map_or(0, |v| v.superview);
    }
    None
}
extern "C-unwind" fn tv_row_for(this: Id, _: Sel, v: Id) -> isize {
    within(this, v).map_or(-1, |r| r.0 as isize)
}
extern "C-unwind" fn tv_column_for(this: Id, _: Sel, v: Id) -> isize {
    within(this, v).filter(|r| !r.1.is_null()).map_or(-1, |r| props::load_or(r.1, "tableColumn", u64::MAX) as isize)
}
extern "C-unwind" fn tv_each_row(this: Id, _: Sel, block: Id) {
    for (r, v) in table(this, |t| t.rows.iter().map(|(&r, v)| (r, v.clone())).collect::<Vec<_>>()) {
        call(block, &[v.get() as u64, r as u64]);
    }
}
extern "C-unwind" fn tv_make(this: Id, _: Sel, name: Id, owner: Id) -> Id {
    let n = string(name).unwrap_or_default();
    if let Some(v) = table(this, |t| t.spare.get_mut(&n).and_then(Vec::pop)) {
        let v = objc_autorelease(objc_retain(v.get()));
        if responds(v, "prepareForReuse") {
            send(v, "prepareForReuse", &[]);
        }
        return v;
    }
    let nib = table(this, |t| t.nibs.get(&n).map_or(NIL, Held::get));
    if nib.is_null() {
        return NIL;
    }
    let mut top = NIL;
    send(nib, "instantiateWithOwner:topLevelObjects:", &[owner as usize, &mut top as *mut Id as usize]);
    let v = list(top).into_iter().find(|&o| is_a(o, "NSView")).unwrap_or(NIL);
    if !v.is_null() && string(send(v, "identifier", &[])).unwrap_or_default().is_empty() {
        send(v, "setIdentifier:", &[name as usize]);
    }
    v
}
extern "C-unwind" fn tv_register(this: Id, _: Sel, nib: Id, name: Id) {
    let n = string(name).unwrap_or_default();
    table(this, |t| if nib.is_null() { drop(t.nibs.remove(&n)) } else { drop(t.nibs.insert(n, Held::new(nib))) });
}
extern "C-unwind" fn tv_select(this: Id, _: Sel, rows: Id, more: bool) {
    ensure(this);
    let mut new = indexes(rows);
    if more {
        new.extend(table(this, |t| t.chosen.clone()));
    }
    if !yes(this, "allowsMultipleSelection") && new.len() > 1 {
        new = new.into_iter().take(1).collect();
    }
    if let Some(&r) = new.first() {
        table(this, |t| t.anchor = r);
    }
    choose(this, new, false);
}
extern "C-unwind" fn tv_select_one(this: Id, s: Sel, r: isize, more: bool) {
    tv_select(this, s, index_set(&BTreeSet::from([r as usize])), more);
}
extern "C-unwind" fn tv_select_all(this: Id, _: Sel, _: Id) {
    if yes(this, "allowsMultipleSelection") {
        choose(this, (0..count(this)).collect(), true);
    }
}
extern "C-unwind" fn tv_select_none(this: Id, _: Sel, _: Id) {
    choose(this, BTreeSet::new(), true);
}
extern "C-unwind" fn tv_deselect(this: Id, _: Sel, r: isize) {
    let mut new = table(this, |t| t.chosen.clone());
    new.remove(&(r as usize));
    choose(this, new, false);
}
extern "C-unwind" fn tv_chosen(this: Id, _: Sel) -> isize {
    // The row chosen last, or the first of them.
    table(this, |t| if t.chosen.contains(&t.anchor) { t.anchor as isize } else { t.chosen.first().map_or(-1, |&r| r as isize) })
}
extern "C-unwind" fn tv_all_chosen(this: Id, _: Sel) -> Id {
    index_set(&table(this, |t| t.chosen.clone()))
}
extern "C-unwind" fn tv_chosen_count(this: Id, _: Sel) -> isize {
    table(this, |t| t.chosen.len() as isize)
}
extern "C-unwind" fn tv_is_chosen(this: Id, _: Sel, r: isize) -> bool {
    table(this, |t| t.chosen.contains(&(r as usize)))
}
extern "C-unwind" fn tv_show_row(this: Id, _: Sel, r: isize) {
    ensure(this);
    show_row(this, r as usize);
}
extern "C-unwind" fn tv_clicked_row(this: Id, _: Sel) -> isize {
    table(this, |t| t.clicked.map_or(-1, |c| c.0 as isize))
}
extern "C-unwind" fn tv_clicked_column(this: Id, _: Sel) -> isize {
    table(this, |t| t.clicked.map_or(-1, |c| c.1))
}
extern "C-unwind" fn tv_draw(this: Id, _: Sel, _: CGRect) {
    let Some(c) = context() else { return };
    let b = view_bounds_rect(this as usize);
    let own = props::load(this, "backgroundColor") as Id;
    c.gstate.fill_color = if own.is_null() { semantic("controlBackgroundColor") } else { colour(own) };
    c.fill_rect(b);
    let seen = visible(this);
    let n = count(this);
    let (first, last) = table(this, |t| (t.tops.partition_point(|&y| y <= seen.origin.y).saturating_sub(1), t.tops.partition_point(|&y| y < seen.origin.y + seen.size.height).min(n)));
    if yes(this, "usesAlternatingRowBackgroundColors") {
        c.gstate.fill_color = semantic("labelColor");
        c.gstate.fill_color[3] = 0.04;
        for r in (first..last).filter(|r| r % 2 == 1) {
            c.fill_rect(row_rect(this, r));
        }
    }
    const VERTICAL: usize = 1;
    const HORIZONTAL: usize = 2;
    let grid = number(this, "gridStyleMask");
    c.gstate.fill_color = semantic("separatorColor");
    if grid & HORIZONTAL != 0 {
        for r in first..last {
            let f = row_rect(this, r);
            c.fill_rect(CGRect::new(0.0, f.origin.y + f.size.height, b.size.width, 1.0));
        }
    }
    if grid & VERTICAL != 0 {
        for (_, _, x, w) in across(this) {
            c.fill_rect(CGRect::new(x + w + spacing(this).width * 0.5 - 1.0, seen.origin.y, 1.0, seen.size.height));
        }
    }
}
/// The triangles of an outline, over its rows.
fn draw_triangle(t: Id, r: usize) {
    if !has_triangle(t, r) {
        return;
    }
    let Some(c) = context() else { return };
    let (b, f) = (triangle(t, r), row_rect(t, r));
    let (open, chosen) = table(t, |x| (x.nodes[r].open, x.chosen.contains(&r)));
    let (x, y) = (b.origin.x + b.size.width * 0.5 - 1.0, f.size.height * 0.5);
    let points = if open { [(x - 3.5, y - 2.0), (x, y + 2.0), (x + 3.5, y - 2.0)] } else { [(x - 2.0, y - 3.5), (x + 2.0, y), (x - 2.0, y + 3.5)] };
    let p = send(class("NSBezierPath"), "bezierPath", &[]);
    crate::drawing::add_line(p, &points.map(|(x, y)| CGPoint { x, y }));
    c.gstate.stroke_color = if chosen && is_active(t) { [1.0; 4] } else { semantic("secondaryLabelColor") };
    crate::drawing::stroke(p, 1.6);
}

// ---------------------------------------------------------------- Rows, cells and columns

fn draw_part(row: Id, m: &str) {
    let b = view_bounds_rect(row as usize);
    let r = obuntu_abi_darwin::guest_call::GuestRect { x: b.origin.x, y: b.origin.y, w: b.size.width, h: b.size.height };
    obuntu_abi_darwin::guest_call::call_c_with_rect(method(row, m), &[row as u64, intern_sel(m) as u64], r);
}
extern "C-unwind" fn rv_draw(this: Id, _: Sel, _: CGRect) {
    let t = props::load(this, "ofTable") as Id;
    draw_part(this, "drawBackgroundInRect:");
    const NO_HIGHLIGHT: usize = usize::MAX;
    if yes(this, "isSelected") && (t.is_null() || number(t, "selectionHighlightStyle") != NO_HIGHLIGHT) {
        draw_part(this, "drawSelectionInRect:");
    }
    draw_part(this, "drawSeparatorInRect:");
    if !t.is_null() && is_outline(t) {
        draw_triangle(t, props::load(this, "row") as usize);
    }
}
extern "C-unwind" fn rv_background(this: Id, _: Sel, _: CGRect) {
    let own = props::load(this, "backgroundColor") as Id;
    if let Some(c) = context().filter(|_| !own.is_null()) {
        c.gstate.fill_color = colour(own);
        c.fill_rect(view_bounds_rect(this as usize));
    }
}
extern "C-unwind" fn rv_selection(this: Id, _: Sel, _: CGRect) {
    let Some(c) = context() else { return };
    let b = view_bounds_rect(this as usize);
    let t = props::load(this, "ofTable") as Id;
    let by = if t.is_null() { 0.0 } else { edge(t) };
    c.gstate.fill_color = semantic(if yes(this, "isEmphasized") { "selectedContentBackgroundColor" } else { "unemphasizedSelectedContentBackgroundColor" });
    c.fill_rounded_rect(CGRect::new(by, 0.0, b.size.width - 2.0 * by, b.size.height), if by > 0.0 { 5.0 } else { 0.0 });
}
extern "C-unwind" fn rv_separator(_: Id, _: Sel, _: CGRect) {
    // Lines between rows are the table's.
}
extern "C-unwind" fn rv_cell(this: Id, _: Sel, i: isize) -> Id {
    cell_of(this, i as usize)
}
extern "C-unwind" fn rv_columns(this: Id, _: Sel) -> isize {
    list(send(this, "subviews", &[])).len() as isize
}
fn set_flag(o: Id, key: &'static str, on: bool) {
    props::store(o, key, Kind::Int, on as u64);
    mark_window_of_view_dirty(o as usize);
}
extern "C-unwind" fn rv_set_selected(this: Id, _: Sel, on: bool) {
    set_flag(this, "selected", on);
}
extern "C-unwind" fn rv_set_emphasized(this: Id, _: Sel, on: bool) {
    set_flag(this, "emphasized", on);
}
extern "C-unwind" fn cv_set_style(this: Id, _: Sel, style: usize) {
    props::store(this, "backgroundStyle", Kind::Int, style as u64);
    // Labels are told by their superview what they are on.
    for v in crate::views::collect_view_subtree(this as usize).into_iter().map(|v| v as Id).filter(|&v| v != this) {
        if is_a(v, "NSControl") {
            props::store(v, "onSelection", Kind::Int, (style == 1) as u64);
        }
    }
    mark_window_of_view_dirty(this as usize);
}
extern "C-unwind" fn yes_down(_: Id, _: Sel) -> bool {
    true
}
extern "C-unwind" fn tc_init(this: Id, _: Sel, name: Id) -> Id {
    props::store(this, "identifier", Kind::Copy, name as u64);
    this
}
extern "C-unwind" fn tc_set_width(this: Id, _: Sel, w: f64) {
    let w = w.clamp(real(this, "minWidth", 10.0), real(this, "maxWidth", 1e7).max(real(this, "minWidth", 10.0)));
    props::store(this, "width", Kind::Real, w.to_bits());
    let t = props::load(this, "tableView") as Id;
    if !t.is_null() {
        fit(t);
        fill(t);
    }
}
extern "C-unwind" fn tc_width(this: Id, _: Sel) -> f64 {
    real(this, "width", 100.0)
}
extern "C-unwind" fn tc_set_hidden(this: Id, _: Sel, on: bool) {
    props::store(this, "hidden", Kind::Int, on as u64);
    let t = props::load(this, "tableView") as Id;
    if !t.is_null() {
        columns_changed(t);
    }
}
extern "C-unwind" fn tc_set_title(this: Id, _: Sel, s: Id) {
    props::store(this, "title", Kind::Copy, s as u64);
    let t = props::load(this, "tableView") as Id;
    if !t.is_null() {
        let h = props::load(t, "headerView") as Id;
        mark_window_of_view_dirty(h as usize);
    }
}
extern "C-unwind" fn tc_header_cell(this: Id, _: Sel) -> Id {
    let own = props::load(this, "headerCell") as Id;
    if !own.is_null() {
        return own;
    }
    let new = objc_autorelease(send(send(class("NSTableHeaderCell"), "alloc", &[]), "init", &[]));
    props::store(new, "column", Kind::Assign, this as u64);
    props::store(this, "headerCell", Kind::Strong, new as u64);
    new
}
extern "C-unwind" fn hc_set(this: Id, _: Sel, s: Id) {
    props::store(this, "stringValue", Kind::Copy, s as u64);
    let c = props::load(this, "column") as Id;
    if !c.is_null() {
        send(c, "setTitle:", &[s as usize]);
    }
}
extern "C-unwind" fn hc_get(this: Id, _: Sel) -> Id {
    let c = props::load(this, "column") as Id;
    let s = if c.is_null() { props::load(this, "stringValue") as Id } else { send(c, "title", &[]) };
    if s.is_null() { text("") } else { s }
}

// ---------------------------------------------------------------- Titles of columns

const HEADER: f64 = 24.0;
fn header(t: Id) {
    let h = props::load(t, "headerView") as Id;
    if h.is_null() {
        return;
    }
    let b = view_bounds_rect(t as usize).size.width;
    let f = view(h).map_or(CGRect::default(), |v| v.frame);
    let tall = if f.size.height > 0.0 { f.size.height } else { HEADER };
    if (f.size.width - b).abs() > 0.5 || f.size.height != tall {
        set_view_frame(h, CGRect::new(0.0, 0.0, b, tall));
    }
}
extern "C-unwind" fn tv_set_header(this: Id, _: Sel, h: Id) {
    props::store(this, "headerView", Kind::Strong, h as u64);
    if !h.is_null() {
        props::store(h, "tableView", Kind::Assign, this as u64);
        header(this);
    }
    let s = send(this, "enclosingScrollView", &[]);
    if !s.is_null() {
        send(s, "tile", &[]);
    }
}
extern "C-unwind" fn hv_draw(this: Id, _: Sel, _: CGRect) {
    let t = props::load(this, "tableView") as Id;
    let (Some(c), false) = (context(), t.is_null()) else { return };
    let b = view_bounds_rect(this as usize);
    c.gstate.fill_color = semantic("controlBackgroundColor");
    c.fill_rect(b);
    let f = CTFont::styled("", 11.0, true);
    let sorted = list(props::load(t, "sortDescriptors") as Id).first().map(|&d| (string(send(d, "key", &[])).unwrap_or_default(), yes(d, "ascending")));
    for (i, col, x, w) in across(t) {
        let title = string(send(col, "title", &[])).unwrap_or_default();
        let room = (w - 6.0).max(1.0);
        let shown = crate::controls::truncate(&title, &f, room);
        obuntu_bridge_cg::CTLine::new(shown, f.clone(), Some(semantic("headerTextColor"))).draw_at(c, x + 2.0, b.size.height * 0.5 + 4.0);
        let own = send(col, "sortDescriptorPrototype", &[]);
        if let Some((_, up)) = sorted.as_ref().filter(|s| !own.is_null() && string(send(own, "key", &[])).as_deref() == Some(s.0.as_str())) {
            let (mx, my) = (x + w - 8.0, b.size.height * 0.5);
            let d = if *up { 1.5 } else { -1.5 };
            let p = send(class("NSBezierPath"), "bezierPath", &[]);
            crate::drawing::add_line(p, &[CGPoint { x: mx - 3.0, y: my + d }, CGPoint { x: mx, y: my - d }, CGPoint { x: mx + 3.0, y: my + d }]);
            c.gstate.stroke_color = semantic("secondaryLabelColor");
            crate::drawing::stroke(p, 1.4);
        }
        if i > 0 {
            c.gstate.fill_color = semantic("separatorColor");
            c.fill_rect(CGRect::new(x - spacing(t).width * 0.5, 5.0, 1.0, b.size.height - 10.0));
        }
    }
    c.gstate.fill_color = semantic("separatorColor");
    c.fill_rect(CGRect::new(0.0, b.size.height - 1.0, b.size.width, 1.0));
}
/// A press on the line between two titles makes the column before it wider; on a title it
/// sorts by it.
extern "C-unwind" fn hv_down(this: Id, _: Sel, event: Id) {
    let t = props::load(this, "tableView") as Id;
    let x = crate::indicators::pointer(this, event).x;
    let on_line = across(t).into_iter().find(|c| (c.2 + c.3 + spacing(t).width * 0.5 - x).abs() < 4.0 && yes(t, "allowsColumnResizing"));
    props::store(this, "dragged", Kind::Assign, on_line.as_ref().map_or(0, |c| c.1 as u64));
    props::store(this, "from", Kind::Real, on_line.map_or(x, |c| c.3 - x).to_bits());
}
extern "C-unwind" fn hv_drag(this: Id, _: Sel, event: Id) {
    let c = props::load(this, "dragged") as Id;
    if !c.is_null() {
        let x = crate::indicators::pointer(this, event).x;
        tc_set_width(c, std::ptr::null(), real(this, "from", 0.0) + x);
        mark_window_of_view_dirty(this as usize);
    }
}
extern "C-unwind" fn hv_up(this: Id, _: Sel, event: Id) {
    let t = props::load(this, "tableView") as Id;
    let dragged = props::load(this, "dragged") as Id;
    if !dragged.is_null() {
        props::store(this, "dragged", Kind::Assign, 0);
        return tell(t, "NSTableViewColumnDidResizeNotification", "tableViewColumnDidResize:", NIL);
    }
    let i = column_at(t, crate::indicators::pointer(this, event).x);
    let Some(&c) = usize::try_from(i).ok().and_then(|i| columns(t).get(i).copied()).as_ref() else { return };
    let own = send(c, "sortDescriptorPrototype", &[]);
    if !own.is_null() {
        let old = props::load(t, "sortDescriptors") as Id;
        let before = list(old);
        let key = send(own, "key", &[]);
        // Again on the same one turns the order round.
        let new = match before.first() {
            Some(&d) if is_same(send(d, "key", &[]), key) => send(d, "reversedSortDescriptor", &[]),
            _ => own,
        };
        let mut all = vec![new];
        all.extend(before.into_iter().filter(|&d| !is_same(send(d, "key", &[]), key)));
        let old = Held::new(old);
        props::store(t, "sortDescriptors", Kind::Copy, array(all) as u64);
        let m = if is_outline(t) { "outlineView:sortDescriptorsDidChange:" } else { "tableView:sortDescriptorsDidChange:" };
        if responds(source(t), m) {
            send(source(t), m, &[t as usize, old.get() as usize]);
        }
        mark_window_of_view_dirty(this as usize);
    }
    let m = if is_outline(t) { "outlineView:didClickTableColumn:" } else { "tableView:didClickTableColumn:" };
    if responds(delegate(t), m) {
        send(delegate(t), m, &[t as usize, c as usize]);
    }
}

// ---------------------------------------------------------------- Interface files

/// Makes the columns of the tables in an interface file, and takes note of the views they
/// have for their cells. The columns come back by their place in the file, for outlets.
pub(crate) fn from_nib(archive: &crate::nib::NibArchive<'_>, known: &HashMap<usize, Id>) -> HashMap<usize, Id> {
    let mut made = HashMap::new();
    let real = |i: usize, k: &str| archive.resolve_real_field(i, k);
    let whole = |i: usize, k: &str| archive.resolve_int_field(i, k);
    for (&i, &t) in known.iter().filter(|(_, v)| is_a(**v, "NSTableView")) {
        let flags = whole(i, "NSTvFlags").unwrap_or(0);
        // `NSTvFlags`, from the top: grid lines, resizing and moving columns, an empty choice,
        // several, and stripes.
        for (k, bit) in [("allowsColumnReordering", 31), ("allowsColumnResizing", 30), ("allowsEmptySelection", 28), ("allowsMultipleSelection", 27), ("allowsColumnSelection", 26), ("usesAlternatingRowBackgroundColors", 23)] {
            props::store(t, k, Kind::Int, (flags >> bit & 1) as u64);
        }
        for (k, name, usual) in [("columnAutoresizingStyle", "NSColumnAutoresizingStyle", 4), ("selectionHighlightStyle", "NSTableViewSelectionHighlightStyle", 0), ("style", "NSTableViewStyle", 0), ("gridStyleMask", "NSGridStyleMask", 0)] {
            props::store(t, k, Kind::Int, whole(i, name).unwrap_or(usual) as u64);
        }
        props::store(t, "rowHeight", Kind::Real, real(i, "NSRowHeight").unwrap_or(17.0).to_bits());
        let gap = CGSize { width: real(i, "NSIntercellSpacingWidth").unwrap_or(3.0), height: real(i, "NSIntercellSpacingHeight").unwrap_or(2.0) };
        table(t, |t| t.spacing = Some(gap));
        for c in archive.resolve_obj_field(i, "NSTableColumns").map(|a| archive.resolve_array_objs(a)).unwrap_or_default() {
            let name = archive.resolve_string_field(c, "NSIdentifier").unwrap_or_default();
            let o = send(send(class("NSTableColumn"), "alloc", &[]), "initWithIdentifier:", &[text(&name) as usize]);
            for (k, key, usual) in [("minWidth", "NSMinWidth", 10.0), ("maxWidth", "NSMaxWidth", 1e7), ("width", "NSWidth", 100.0)] {
                props::store(o, k, Kind::Real, real(c, key).unwrap_or(usual).to_bits());
            }
            props::store(o, "hidden", Kind::Int, archive.resolve_bool_field(c, "NSHidden").unwrap_or(false) as u64);
            if let Some(s) = archive.resolve_obj_field(c, "NSHeaderCell").and_then(|h| archive.resolve_string_field(h, "NSContents")) {
                props::store(o, "title", Kind::Copy, text(&s) as u64);
            }
            tv_add_column(t, std::ptr::null(), objc_autorelease(o));
            made.insert(c, o);
        }
        let Some(views) = archive.resolve_obj_field(i, "NSTableViewArchivedReusableViewsKey") else { continue };
        let pairs = archive.resolve_array_objs(views);
        for p in pairs.chunks_exact(2) {
            let (Some(name), Some(data)) = (archive.resolve_string(p[0]), archive.resolve_obj_field(p[1], "NSNibFileData").and_then(|d| archive.bytes(d))) else { continue };
            let d = send(class("NSData"), "dataWithBytes:length:", &[data.as_ptr() as usize, data.len()]);
            let nib = objc_autorelease(send(send(class("NSNib"), "alloc", &[]), "initWithNibData:bundle:", &[d as usize, 0]));
            table(t, |t| t.nibs.insert(name, Held::new(nib)));
        }
    }
    for (&i, &h) in known.iter().filter(|(_, v)| is_a(**v, "NSTableHeaderView")) {
        if let Some(&t) = archive.resolve_obj_field(i, "NSTableView").and_then(|t| known.get(&t)) {
            tv_set_header(t, std::ptr::null(), h);
        }
    }
    made
}

pub fn register() {
    use obuntu_abi_foundation::payload::{override_method, subclass};
    let replace = |c: Id, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    let whole = |c: Id, keys: &[(&'static str, u64)]| keys.iter().for_each(|&(k, usual)| props::property(c as *mut _, k, Kind::Int, None, usual));

    let c = subclass("NSTableColumn", "NSObject");
    for (k, usual) in [("minWidth", 10.0f64), ("maxWidth", 1e7)] {
        props::property(c as *mut _, k, Kind::Real, None, usual.to_bits());
    }
    whole(c, &[("resizingMask", 3)]);
    props::bool_is_properties(c as *mut _, &[("editable", true), ("hidden", false)]);
    for (k, kind) in [("identifier", Kind::Copy), ("title", Kind::Copy), ("headerToolTip", Kind::Copy), ("sortDescriptorPrototype", Kind::Strong), ("dataCell", Kind::Strong), ("headerCell", Kind::Strong), ("tableView", Kind::Assign)] {
        props::property(c as *mut _, k, kind, None, 0);
    }
    replace(c, &[
        ("initWithIdentifier:", tc_init as P),
        ("width", tc_width as P),
        ("setWidth:", tc_set_width as P),
        ("setHidden:", tc_set_hidden as P),
        ("setTitle:", tc_set_title as P),
        ("headerCell", tc_header_cell as P),
    ]);
    let h = subclass("NSTableHeaderCell", "NSObject");
    whole(h, &[("alignment", 0)]);
    props::property(h as *mut _, "font", Kind::Strong, None, 0);
    replace(h, &[("setStringValue:", hc_set as P), ("stringValue", hc_get as P), ("setTitle:", hc_set as P), ("title", hc_get as P)]);

    let r = subclass("NSTableRowView", "NSView");
    whole(r, &[("selectionHighlightStyle", 0), ("draggingDestinationFeedbackStyle", 0), ("indentationForDropOperation", 0)]);
    props::bool_is_properties(r as *mut _, &[("selected", false), ("emphasized", false), ("groupRowStyle", false), ("floating", false), ("previousRowSelected", false), ("nextRowSelected", false), ("targetForDropOperation", false)]);
    props::property(r as *mut _, "backgroundColor", Kind::Strong, None, 0);
    replace(r, &[
        ("isFlipped", yes_down as P),
        ("drawRect:", rv_draw as P),
        ("drawBackgroundInRect:", rv_background as P),
        ("drawSelectionInRect:", rv_selection as P),
        ("drawSeparatorInRect:", rv_separator as P),
        ("setSelected:", rv_set_selected as P),
        ("setEmphasized:", rv_set_emphasized as P),
        ("viewAtColumn:", rv_cell as P),
        ("numberOfColumns", rv_columns as P),
    ]);
    let v = subclass("NSTableCellView", "NSView");
    for (k, kind) in [("objectValue", Kind::Strong), ("textField", Kind::Assign), ("imageView", Kind::Assign)] {
        props::property(v as *mut _, k, kind, None, 0);
    }
    whole(v, &[("backgroundStyle", 0), ("rowSizeStyle", 0)]);
    replace(v, &[("setBackgroundStyle:", cv_set_style as P)]);

    let hv = subclass("NSTableHeaderView", "NSView");
    props::property(hv as *mut _, "tableView", Kind::Assign, None, 0);
    replace(hv, &[("isFlipped", yes_down as P), ("drawRect:", hv_draw as P), ("mouseDown:", hv_down as P), ("mouseDragged:", hv_drag as P), ("mouseUp:", hv_up as P)]);

    let t = class("NSTableView");
    whole(t, &[("allowsColumnReordering", 1), ("allowsColumnResizing", 1), ("allowsMultipleSelection", 0), ("allowsEmptySelection", 1), ("allowsColumnSelection", 0), ("allowsTypeSelect", 1), ("usesAlternatingRowBackgroundColors", 0), ("usesAutomaticRowHeights", 0), ("columnAutoresizingStyle", 4), ("selectionHighlightStyle", 0), ("style", 0), ("gridStyleMask", 0), ("rowSizeStyle", 0), ("floatsGroupRows", 0), ("draggingDestinationFeedbackStyle", 0), ("verticalMotionCanBeginDrag", 1), ("autosaveTableColumns", 0), ("doubleAction", 0), ("rowActionsVisible", 0), ("usesStaticContents", 0)]);
    for (k, kind) in [("dataSource", Kind::Assign), ("delegate", Kind::Assign), ("backgroundColor", Kind::Strong), ("gridColor", Kind::Strong), ("sortDescriptors", Kind::Copy), ("headerView", Kind::Strong), ("cornerView", Kind::Strong), ("autosaveName", Kind::Copy), ("highlightedTableColumn", Kind::Strong)] {
        props::property(t as *mut _, k, kind, None, 0);
    }
    replace(t, &[
        ("isFlipped", yes_down as P),
        ("drawRect:", tv_draw as P),
        ("layout", tv_layout as P),
        ("tile", tv_layout as P),
        ("setDataSource:", tv_set_source as P),
        ("setDelegate:", tv_set_delegate as P),
        ("setHeaderView:", tv_set_header as P),
        ("reloadData", tv_reload as P),
        ("noteNumberOfRowsChanged", tv_reload as P),
        ("reloadDataForRowIndexes:columnIndexes:", tv_reload_some as P),
        ("noteHeightOfRowsWithIndexesChanged:", tv_heights as P),
        ("beginUpdates", tv_begin as P),
        ("endUpdates", tv_end as P),
        ("insertRowsAtIndexes:withAnimation:", tv_insert as P),
        ("removeRowsAtIndexes:withAnimation:", tv_remove as P),
        ("moveRowAtIndex:toIndex:", tv_move as P),
        ("numberOfRows", tv_rows as P),
        ("numberOfColumns", tv_column_count as P),
        ("tableColumns", tv_columns as P),
        ("addTableColumn:", tv_add_column as P),
        ("removeTableColumn:", tv_remove_column as P),
        ("columnWithIdentifier:", tv_column_named as P),
        ("tableColumnWithIdentifier:", tv_column_with as P),
        ("intercellSpacing", tv_spacing as P),
        ("setIntercellSpacing:", tv_set_spacing as P),
        ("rowHeight", tv_height as P),
        ("setRowHeight:", tv_set_height as P),
        ("rowAtPoint:", tv_row_at as P),
        ("columnAtPoint:", tv_column_at as P),
        ("rectOfRow:", tv_row_rect as P),
        ("rectOfColumn:", tv_column_rect as P),
        ("frameOfCellAtColumn:row:", tv_cell_rect as P),
        ("rowsInRect:", tv_rows_in as P),
        ("rowViewAtRow:makeIfNecessary:", tv_row_view as P),
        ("viewAtColumn:row:makeIfNecessary:", tv_view_at as P),
        ("rowForView:", tv_row_for as P),
        ("columnForView:", tv_column_for as P),
        ("enumerateAvailableRowViewsUsingBlock:", tv_each_row as P),
        ("makeViewWithIdentifier:owner:", tv_make as P),
        ("registerNib:forIdentifier:", tv_register as P),
        ("selectRowIndexes:byExtendingSelection:", tv_select as P),
        ("selectRow:byExtendingSelection:", tv_select_one as P),
        ("selectAll:", tv_select_all as P),
        ("deselectAll:", tv_select_none as P),
        ("deselectRow:", tv_deselect as P),
        ("selectedRow", tv_chosen as P),
        ("selectedRowIndexes", tv_all_chosen as P),
        ("numberOfSelectedRows", tv_chosen_count as P),
        ("isRowSelected:", tv_is_chosen as P),
        ("scrollRowToVisible:", tv_show_row as P),
        ("clickedRow", tv_clicked_row as P),
        ("clickedColumn", tv_clicked_column as P),
        ("acceptsFirstResponder", tv_yes as P),
        ("becomeFirstResponder", tv_focus as P),
        ("resignFirstResponder", tv_focus as P),
        ("mouseDown:", tv_down as P),
        ("mouseDragged:", tv_drag as P),
        ("draggingSession:sourceOperationMaskForDraggingContext:", tv_drag_mask as P),
        ("setDraggingSourceOperationMask:forLocal:", tv_set_drag_mask as P),
        ("draggingSession:willBeginAtPoint:", tv_drag_begins as P),
        ("draggingSession:endedAtPoint:operation:", tv_drag_ends as P),
        ("draggingEntered:", tv_drop_over as P),
        ("draggingUpdated:", tv_drop_over as P),
        ("draggingExited:", tv_drop_leaves as P),
        ("performDragOperation:", tv_drop as P),
        ("setDropRow:dropOperation:", tv_set_drop as P),
        ("mouseUp:", tv_up as P),
        ("menuForEvent:", tv_menu as P),
        ("keyDown:", tv_key as P),
        ("moveUp:", tv_up_row as P),
        ("moveDown:", tv_down_row as P),
        ("moveUpAndModifySelection:", tv_up_more as P),
        ("moveDownAndModifySelection:", tv_down_more as P),
        ("moveToBeginningOfDocument:", tv_first_row as P),
        ("moveToEndOfDocument:", tv_last_row as P),
        ("scrollToBeginningOfDocument:", tv_first_row as P),
        ("scrollToEndOfDocument:", tv_last_row as P),
        ("insertNewline:", tv_enter as P),
    ]);
    let o = class("NSOutlineView");
    props::property(o as *mut _, "indentationPerLevel", Kind::Real, None, 16f64.to_bits());
    props::property(o as *mut _, "outlineTableColumn", Kind::Assign, None, 0);
    replace(o, &[("setDropItem:dropChildIndex:", ov_set_drop as P)]);
    whole(o, &[("autoresizesOutlineColumn", 1), ("indentationMarkerFollowsCell", 1), ("autosaveExpandedItems", 0), ("stronglyReferencesItems", 1), ("userInterfaceLayoutDirection", 0)]);
    replace(o, &[
        ("expandItem:", ov_open as P),
        ("expandItem:expandChildren:", ov_open_all as P),
        ("collapseItem:", ov_close as P),
        ("collapseItem:collapseChildren:", ov_close_all as P),
        ("isItemExpanded:", ov_is_open as P),
        ("isExpandable:", ov_opens as P),
        ("itemAtRow:", ov_item as P),
        ("rowForItem:", ov_row as P),
        ("parentForItem:", ov_parent as P),
        ("child:ofItem:", ov_child as P),
        ("numberOfChildrenOfItem:", ov_children as P),
        ("childIndexForItem:", ov_child_index as P),
        ("levelForItem:", ov_level as P),
        ("levelForRow:", ov_level_row as P),
        ("reloadItem:", ov_reload as P),
        ("reloadItem:reloadChildren:", ov_reload_all as P),
        ("insertItemsAtIndexes:inParent:withAnimation:", ov_changed as P),
        ("removeItemsAtIndexes:inParent:withAnimation:", ov_changed as P),
        ("moveItemAtIndex:inParent:toIndex:inParent:", ov_moved as P),
        ("frameOfOutlineCellAtRow:", ov_triangle as P),
        ("moveLeft:", ov_left as P),
        ("moveRight:", ov_right as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    static TREE: [&[&str]; 3] = [&["Fruit", "Tools"], &["Apple", "Pear"], &["Saw"]];
    extern "C-unwind" fn rows(_: Id, _: Sel, _: Id) -> isize {
        100
    }
    extern "C-unwind" fn value(_: Id, _: Sel, _: Id, _: Id, r: isize) -> Id {
        text(&format!("Row {r}"))
    }
    extern "C-unwind" fn may(_: Id, _: Sel, _: Id, r: isize) -> bool {
        r != 3
    }
    fn under(item: Id) -> usize {
        match string(item).as_deref() {
            None => 0,
            Some("Fruit") => 1,
            Some("Tools") => 2,
            _ => 9,
        }
    }
    extern "C-unwind" fn children_of(_: Id, _: Sel, _: Id, item: Id) -> isize {
        TREE.get(under(item)).map_or(0, |t| t.len() as isize)
    }
    extern "C-unwind" fn child_of(_: Id, _: Sel, _: Id, i: isize, item: Id) -> Id {
        text(TREE[under(item)][i as usize])
    }
    extern "C-unwind" fn opens(_: Id, _: Sel, _: Id, item: Id) -> bool {
        under(item) < 9
    }
    extern "C-unwind" fn item_value(_: Id, _: Sel, _: Id, _: Id, item: Id) -> Id {
        item
    }
    fn shown(class_name: &str) -> Id {
        crate::init_appkit_classes();
        let s = obuntu_abi_foundation::payload::subclass("TestRows", "NSObject");
        methods(s, &[
            ("numberOfRowsInTableView:", rows as P),
            ("tableView:objectValueForTableColumn:row:", value as P),
            ("tableView:shouldSelectRow:", may as P),
            ("outlineView:numberOfChildrenOfItem:", children_of as P),
            ("outlineView:child:ofItem:", child_of as P),
            ("outlineView:isItemExpandable:", opens as P),
            ("outlineView:objectValueForTableColumn:byItem:", item_value as P),
        ]);
        let source = send(send(s, "alloc", &[]), "init", &[]);
        let win = crate::window::create_window("table", 200, 100);
        let scroll = make_scroll();
        send(send(win, "contentView", &[]), "addSubview:", &[scroll as usize]);
        let t = send(send(class(class_name), "alloc", &[]), "init", &[]);
        let c = send(send(class("NSTableColumn"), "alloc", &[]), "initWithIdentifier:", &[text("one") as usize]);
        send(t, "addTableColumn:", &[c as usize]);
        send(t, "setDataSource:", &[source as usize]);
        send(t, "setDelegate:", &[source as usize]);
        send(scroll, "setDocumentView:", &[t as usize]);
        send(t, "layout", &[]);
        t
    }
    fn make_scroll() -> Id {
        let s = send(send(class("NSScrollView"), "alloc", &[]), "init", &[]);
        set_view_frame(s, CGRect::new(0.0, 0.0, 200.0, 100.0));
        s
    }
    fn words(t: Id) -> Vec<String> {
        table(t, |t| t.rows.values().map(Held::get).collect::<Vec<_>>()).into_iter().map(words_in).collect()
    }

    #[test]
    fn only_rows_in_sight_are_made() {
        let t = shown("NSTableView");
        assert_eq!(send(t, "numberOfRows", &[]) as isize, 100);
        assert_eq!(view(t).unwrap().frame.size.height, 1900.0, "17 a row, and 2 between");
        let made = words(t);
        assert!(made.len() < 12 && made[0] == "Row 0", "{made:?}");
        send(t, "scrollRowToVisible:", &[50]);
        let made = words(t);
        assert!(made.len() < 16 && made.contains(&"Row 50".to_owned()) && !made.contains(&"Row 0".to_owned()), "{made:?}");
        assert_eq!(row_at(t, CGPoint { x: 5.0, y: 19.0 * 50.0 + 3.0 }), 50);
    }

    #[test]
    fn a_table_takes_the_room_it_is_given() {
        let t = shown("NSTableView");
        let clip = view(t).unwrap().superview;
        let scroll = view(clip as Id).unwrap().superview as Id;
        for w in [350.0, 150.0] {
            crate::views::change_view_frame(scroll, CGRect::new(0.0, 0.0, w, 100.0));
            assert_eq!(view(t).unwrap().frame.size.width, view(clip as Id).unwrap().frame.size.width);
            assert!((view(t).unwrap().frame.size.width - w).abs() <= 2.0);
        }
    }

    #[test]
    fn rows_are_chosen_with_the_keys() {
        let t = shown("NSTableView");
        send(t, "setAllowsMultipleSelection:", &[1]);
        for m in ["moveDown:", "moveDown:", "moveDown:"] {
            send(t, m, &[0]);
        }
        assert_eq!(send(t, "selectedRow", &[]) as isize, 2);
        send(t, "moveDown:", &[0]);
        assert_eq!(send(t, "selectedRow", &[]) as isize, 4, "the app does not let row 3 be chosen");
        send(t, "moveDownAndModifySelection:", &[0]);
        send(t, "moveDownAndModifySelection:", &[0]);
        assert_eq!(table(t, |t| t.chosen.iter().copied().collect::<Vec<_>>()), [4, 5, 6]);
        send(t, "removeRowsAtIndexes:withAnimation:", &[index_set(&BTreeSet::from([0, 5])) as usize, 0]);
        assert_eq!(table(t, |t| t.chosen.iter().copied().collect::<Vec<_>>()), [3, 4], "the choice goes along");
        find_typed(t, "row 7");
        assert_eq!(send(t, "selectedRow", &[]) as isize, 7);
    }

    #[test]
    fn an_outline_opens_and_closes() {
        let t = shown("NSOutlineView");
        assert_eq!(words(t), ["Fruit", "Tools"]);
        send(t, "expandItem:", &[text("Fruit") as usize]);
        assert_eq!(words(t), ["Fruit", "Apple", "Pear", "Tools"]);
        assert_eq!((send(t, "levelForRow:", &[1]) as isize, send(t, "rowForItem:", &[text("Tools") as usize]) as isize), (1, 3));
        send(t, "selectRowIndexes:byExtendingSelection:", &[index_set(&BTreeSet::from([3])) as usize, 0]);
        send(t, "collapseItem:", &[text("Fruit") as usize]);
        assert_eq!((words(t), send(t, "selectedRow", &[]) as isize), (vec!["Fruit".to_owned(), "Tools".to_owned()], 1), "what is chosen is known by its item");
        send(t, "moveRight:", &[0]);
        assert_eq!(words(t), ["Fruit", "Tools", "Saw"]);
        send(t, "expandItem:expandChildren:", &[0, 1]);
        assert_eq!(count(t), 5);
    }
}
