//! `NSCollectionView` and `NSCollectionViewItem`: shows what its layout places in sight,
//! uses items again that went out of it, and keeps the selection.

use crate::collection_layout as layout;
use crate::collection_layout::{ask_with_rect, method, new, number, path_object, path_of, shown, yes, Path, Shown, DECORATION, ITEM};
use crate::controls::view;
use crate::drawing::{colour, context};
use crate::state::{store, ViewKind, ViewState};
use crate::views::{mark_window_of_view_dirty, set_view_frame, view_add_subview, view_bounds_rect};
use obuntu_abi_foundation::extras::raise;
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGPoint, CGRect, CGSize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// An element that is shown: an item (whose view it is) or a view on its own.
#[derive(Clone)]
struct Seen {
    element: Held,
    view: Held,
    z: isize,
}
type Key = (usize, Option<String>, Path);
#[derive(Default)]
struct Views {
    loaded: bool,
    counts: Vec<usize>,
    seen: BTreeMap<Key, Seen>,
    spare: HashMap<(Option<String>, String), Vec<Held>>,
    /// Classes and interface files for identifiers, by kind (none for items).
    makers: HashMap<(Option<String>, String), Held>,
    chosen: BTreeSet<Path>,
    anchor: Option<Path>,
    busy: bool,
    again: bool,
    batch: usize,
    updates: Vec<Update>,
    /// Where the pointer went down, and what was chosen then, while a frame is drawn.
    band: Option<(CGPoint, BTreeSet<Path>)>,
    pressed: Option<Path>,
    dragged: BTreeSet<Path>,
    drop: Option<(Path, bool)>,
}
#[derive(Clone, Debug)]
enum Update {
    Insert(Path),
    Delete(Path),
    Move(Path, Path),
    Reload(Path),
    InsertSection(usize),
    DeleteSection(usize),
    MoveSection(usize, usize),
}
fn views<R>(v: Id, f: impl FnOnce(&mut Views) -> R) -> R {
    with::<Views, R>(props::companion::<Views>(v, "collection"), f)
}
fn source(v: Id) -> Id {
    props::load(v, "dataSource") as Id
}
fn delegate(v: Id) -> Id {
    props::load(v, "delegate") as Id
}
/// What it is seen through: the clip view's room, without what lies over its edges.
pub(crate) fn room(v: Id) -> CGSize {
    let up = view(v).map_or(0, |v| v.superview) as Id;
    if !is_a(up, "NSClipView") {
        return view_bounds_rect(v as usize).size;
    }
    let (s, [t, l, b, r]) = (view_bounds_rect(up as usize).size, crate::scrolling::insets_of(up));
    CGSize { width: (s.width - l - r).max(0.0), height: (s.height - t - b).max(0.0) }
}
fn the_layout(v: Id) -> Id {
    let l = props::load(v, "collectionViewLayout") as Id;
    if !l.is_null() {
        return l;
    }
    // The older kind says how large its items are itself, or takes the size of the first.
    let size = |k: &'static str| with::<Pair, _>(props::companion::<Pair>(v, k), |p| p.0);
    let mut least = size("minItemSize");
    if least.width <= 0.0 {
        let p = send(v, "itemPrototype", &[]);
        let f = if p.is_null() { None } else { view(send(p, "view", &[])) };
        least = f.map_or(CGSize { width: 50.0, height: 50.0 }, |f| f.frame.size);
    }
    let l = layout::grid(least, size("maxItemSize"), number(v, "maxNumberOfColumns"), number(v, "maxNumberOfRows"));
    props::store(v, "collectionViewLayout", Kind::Strong, l as u64);
    props::store(l, "collectionView", Kind::Assign, v as u64);
    l
}
#[derive(Default)]
struct Pair(CGSize);

// ---------------------------------------------------------------- Counting

pub(crate) fn counts(v: Id) -> Vec<usize> {
    if v.is_null() {
        return Vec::new();
    }
    ensure(v);
    views(v, |c| c.counts.clone())
}
fn ask_counts(v: Id) -> Vec<usize> {
    let s = source(v);
    if s.is_null() {
        return vec![list(send(v, "content", &[])).len()];
    }
    let m = "numberOfSectionsInCollectionView:";
    let n = if responds(s, m) { (send(s, m, &[v as usize]) as isize).max(0) as usize } else { 1 };
    (0..n).map(|k| (send(s, "collectionView:numberOfItemsInSection:", &[v as usize, k]) as isize).max(0) as usize).collect()
}
fn ensure(v: Id) {
    if views(v, |c| std::mem::replace(&mut c.loaded, true)) {
        return;
    }
    let n = ask_counts(v);
    views(v, |c| {
        c.chosen.retain(|&(s, i)| n.get(s).is_some_and(|&n| i < n));
        c.counts = n;
    });
}
pub(crate) fn needs_layout(v: Id) {
    if v.is_null() {
        return;
    }
    views(v, |c| c.again = true);
    send(v, "setNeedsLayout:", &[1]);
    mark_window_of_view_dirty(v as usize);
}

// ---------------------------------------------------------------- What is in sight

/// What is seen of the view, whichever window it is in.
fn sight(v: Id) -> CGRect {
    let up = view(v).map_or(0, |v| v.superview) as Id;
    if !is_a(up, "NSClipView") {
        return view_bounds_rect(v as usize);
    }
    crate::views::convert_rect(view_bounds_rect(up as usize), up as usize, v as usize)
}
/// Shows what the layout has in sight, and puts the rest away.
fn tile(v: Id) {
    if views(v, |c| c.batch > 0 || std::mem::replace(&mut c.busy, true)) {
        views(v, |c| c.again = true);
        return;
    }
    // A size that is only known once an item is there moves the ones after it.
    const ROUNDS: usize = 8;
    for _ in 0..ROUNDS {
        views(v, |c| c.again = false);
        pooled(|| tile_once(v));
        if !views(v, |c| c.again) && layout::is_valid(the_layout(v)) {
            break;
        }
    }
    views(v, |c| c.busy = false);
}
fn tile_once(v: Id) {
    let l = the_layout(v);
    ensure(v);
    if !layout::is_valid(l) || layout::outgrown(l, sight(v)) {
        layout::prepare(l);
    }
    let (width, height) = obuntu_abi_darwin::guest_call::call_c_for_pair(method(l, "collectionViewContentSize"), &[l as u64, intern_sel("collectionViewContentSize") as u64], &[]);
    let up = view(v).map_or(0, |v| v.superview) as Id;
    if is_a(up, "NSClipView") {
        let seen = room(v);
        let f = view(v).map_or(CGRect::default(), |v| v.frame);
        let to = CGSize { width: width.max(seen.width), height: height.max(seen.height) };
        if (to.width - f.size.width).abs() > 0.01 || (to.height - f.size.height).abs() > 0.01 {
            set_view_frame(v, CGRect { origin: f.origin, size: to });
        }
    }
    let seen = sight(v);
    if seen.size.width <= 0.0 || seen.size.height <= 0.0 {
        return;
    }
    // A little more than is seen, so that scrolling finds it there.
    const MORE: f64 = 80.0;
    let around = CGRect::new(seen.origin.x - MORE, seen.origin.y - MORE, seen.size.width + 2.0 * MORE, seen.size.height + 2.0 * MORE);
    let all: Vec<(Id, Shown)> = list(ask_with_rect(l, "layoutAttributesForElementsInRect:", around)).into_iter().map(|a| (a, shown(a))).collect();
    let wanted: BTreeSet<Key> = all.iter().map(|(_, s)| (s.category, s.kind.clone(), s.path)).collect();
    let gone: Vec<(Key, Seen)> = views(v, |c| {
        let out: Vec<Key> = c.seen.keys().filter(|k| !wanted.contains(k)).cloned().collect();
        out.into_iter().filter_map(|k| c.seen.remove(&k).map(|s| (k, s))).collect()
    });
    for (k, s) in gone {
        retire(v, &k, s, true);
    }
    for (a, s) in &all {
        show(v, l, *a, s);
    }
    order(v);
    mark_window_of_view_dirty(v as usize);
}
/// Puts an element that is no longer shown aside for another.
fn retire(v: Id, k: &Key, s: Seen, tell: bool) {
    let (category, kind, path) = k;
    let (d, e) = (delegate(v), s.element.get());
    if tell {
        if *category == ITEM {
            let m = "collectionView:didEndDisplayingItem:forRepresentedObjectAtIndexPath:";
            if responds(d, m) {
                send(d, m, &[v as usize, e as usize, path_object(*path) as usize]);
            }
        } else if *category != DECORATION {
            let m = "collectionView:didEndDisplayingSupplementaryView:forElementOfKind:atIndexPath:";
            if responds(d, m) {
                send(d, m, &[v as usize, e as usize, text(kind.as_deref().unwrap_or_default()) as usize, path_object(*path) as usize]);
            }
        }
    }
    send(s.view.get(), "removeFromSuperview", &[]);
    let name = props::load(e, "collectionIdentifier") as Id;
    if let Some(name) = string(name) {
        views(v, |c| c.spare.entry((kind.clone(), name)).or_default().push(s.element));
    }
}
fn show(v: Id, l: Id, a: Id, s: &Shown) {
    let key = (s.category, s.kind.clone(), s.path);
    let known = views(v, |c| c.seen.get(&key).cloned());
    let is_new = known.is_none();
    let seen = match known {
        Some(k) => k,
        None => {
            let element = make_element(v, l, s);
            if element.is_null() {
                return;
            }
            let view_of = if s.category == ITEM { send(element, "view", &[]) } else { element };
            if view_of.is_null() {
                return;
            }
            store().lock().unwrap().views.entry(view_of as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, CGRect::default()));
            let new = Seen { element: Held::new(element), view: Held::new(view_of), z: s.z };
            views(v, |c| c.seen.insert(key.clone(), new.clone()));
            new
        }
    };
    let (e, w) = (seen.element.get(), seen.view.get());
    // Where it is says the frame, not constraints from the time it was made.
    crate::views::change_view_frame(w, s.frame);
    if is_new {
        if s.category == ITEM {
            props::store(e, "collectionView", Kind::Assign, v as u64);
            let on = views(v, |c| c.chosen.contains(&s.path));
            if yes(e, "isSelected") != on {
                send(e, "setSelected:", &[on as usize]);
            }
        }
        view_add_subview(v, w);
    }
    if responds(e, "applyLayoutAttributes:") {
        send(e, "applyLayoutAttributes:", &[a as usize]);
    }
    if yes(w, "isHidden") != s.hidden {
        send(w, "setHidden:", &[s.hidden as usize]);
    }
    if (asks_real(w, "alphaValue") - s.alpha).abs() > 0.001 {
        obuntu_abi_darwin::guest_call::call_c_fp(method(w, "setAlphaValue:"), &[w as u64, intern_sel("setAlphaValue:") as u64], &[s.alpha]);
    }
    views(v, |c| {
        if let Some(k) = c.seen.get_mut(&key) {
            k.z = s.z;
        }
    });
    if layout::is_guessed(l, &s.kind, s.path) {
        let f = if responds(e, "preferredLayoutAttributesFittingAttributes:") {
            let b = send(e, "preferredLayoutAttributesFittingAttributes:", &[objc_autorelease(send(a, "copy", &[])) as usize]);
            if b.is_null() { s.frame.size } else { shown(b).frame.size }
        } else {
            fitting(w)
        };
        if layout::measured(l, &s.kind, s.path, f) && ((f.width - s.frame.size.width).abs() > 0.5 || (f.height - s.frame.size.height).abs() > 0.5) {
            send(l, "invalidateLayout", &[]);
        }
    }
    let d = delegate(v);
    if is_new && s.category == ITEM {
        let m = "collectionView:willDisplayItem:forRepresentedObjectAtIndexPath:";
        if responds(d, m) {
            send(d, m, &[v as usize, e as usize, path_object(s.path) as usize]);
        }
    } else if is_new && s.category != DECORATION {
        let m = "collectionView:willDisplaySupplementaryView:forElementKind:atIndexPath:";
        if responds(d, m) {
            send(d, m, &[v as usize, e as usize, text(s.kind.as_deref().unwrap_or_default()) as usize, path_object(s.path) as usize]);
        }
    }
}
fn fitting(w: Id) -> CGSize {
    let (width, height) = obuntu_abi_darwin::guest_call::call_c_for_pair(method(w, "fittingSize"), &[w as u64, intern_sel("fittingSize") as u64], &[]);
    CGSize { width, height }
}
/// Views lie over each other as their layout says.
fn order(v: Id) {
    let z: HashMap<usize, isize> = views(v, |c| c.seen.values().map(|s| (s.view.get() as usize, s.z)).collect());
    if z.values().all(|&z| z == 0) {
        return;
    }
    let behind = props::load(v, "backgroundView") as usize;
    if let Some(s) = store().lock().unwrap().views.get_mut(&(v as usize)) {
        s.subviews.sort_by_key(|s| if *s == behind { isize::MIN } else { z.get(s).copied().unwrap_or(isize::MAX) });
    }
}
fn make_element(v: Id, l: Id, s: &Shown) -> Id {
    let path = path_object(s.path);
    match s.category {
        ITEM => {
            let d = source(v);
            if d.is_null() {
                let o = list(send(v, "content", &[])).get(s.path.1).copied().unwrap_or(NIL);
                return objc_autorelease(send(v, "newItemForRepresentedObject:", &[o as usize]));
            }
            send(d, "collectionView:itemForRepresentedObjectAtIndexPath:", &[v as usize, path as usize])
        }
        DECORATION => make_view(layout::decoration_maker(l, s.kind.as_deref().unwrap_or_default()), v),
        _ => {
            let (d, m) = (source(v), "collectionView:viewForSupplementaryElementOfKind:atIndexPath:");
            if responds(d, m) { send(d, m, &[v as usize, text(s.kind.as_deref().unwrap_or_default()) as usize, path as usize]) } else { NIL }
        }
    }
}
fn is_nib(maker: Id) -> bool {
    is_a(maker, "NSNib")
}
fn from_file(nib: Id, owner: Id, kind: &str) -> Id {
    let mut top = NIL;
    send(nib, "instantiateWithOwner:topLevelObjects:", &[owner as usize, &mut top as *mut Id as usize]);
    list(top).into_iter().find(|&o| is_a(o, kind)).unwrap_or(NIL)
}
/// A view from a class or an interface file.
fn make_view(maker: Id, owner: Id) -> Id {
    if maker.is_null() {
        return NIL;
    }
    if is_nib(maker) {
        return from_file(maker, owner, "NSView");
    }
    let raw = send(maker, "alloc", &[]);
    let o = obuntu_abi_darwin::guest_call::call_c_with_rect(method(raw, "initWithFrame:"), &[raw as u64, intern_sel("initWithFrame:") as u64], layout::guest(CGRect::default())) as Id;
    if o.is_null() { NIL } else { objc_autorelease(o) }
}
fn spare(v: Id, kind: &Option<String>, name: &str) -> Id {
    let Some(e) = views(v, |c| c.spare.get_mut(&(kind.clone(), name.to_owned())).and_then(Vec::pop)) else { return NIL };
    // It is ours no longer; whoever asked keeps it.
    let e = objc_autorelease(objc_retain(e.get()));
    if responds(e, "prepareForReuse") {
        send(e, "prepareForReuse", &[]);
    }
    e
}
extern "C-unwind" fn cv_make_item(v: Id, _: Sel, name: Id, _path: Id) -> Id {
    let n = string(name).unwrap_or_default();
    let old = spare(v, &None, &n);
    if !old.is_null() {
        return old;
    }
    let mut maker = views(v, |c| c.makers.get(&(None, n.clone())).map_or(NIL, Held::get));
    if maker.is_null() {
        // What was not registered is found by its name: a file, or a class.
        let nib = objc_autorelease(send(send(class("NSNib"), "alloc", &[]), "initWithNibNamed:bundle:", &[name as usize, 0]));
        maker = if nib.is_null() { crate::state::class_named(&n) } else { nib };
    }
    let item = match () {
        () if maker.is_null() => NIL,
        () if is_nib(maker) => from_file(maker, v, "NSCollectionViewItem"),
        () => objc_autorelease(send(send(maker, "alloc", &[]), "initWithNibName:bundle:", &[0, 0])),
    };
    if item.is_null() {
        raise("NSInternalInconsistencyException", &format!("could not load an item with identifier {n}: no class or interface file for it has an NSCollectionViewItem"));
        return NIL;
    }
    props::store(item, "collectionIdentifier", Kind::Copy, name as u64);
    if responds(item, "setIdentifier:") && string(send(item, "identifier", &[])).is_none_or(|i| i.is_empty()) {
        send(item, "setIdentifier:", &[name as usize]);
    }
    props::store(item, "collectionView", Kind::Assign, v as u64);
    item
}
extern "C-unwind" fn cv_make_extra(v: Id, _: Sel, kind: Id, name: Id, _path: Id) -> Id {
    let (k, n) = (string(kind), string(name).unwrap_or_default());
    let old = spare(v, &k, &n);
    if !old.is_null() {
        return old;
    }
    let maker = views(v, |c| c.makers.get(&(k.clone(), n.clone())).map_or(NIL, Held::get));
    let w = make_view(maker, v);
    if w.is_null() {
        raise("NSInternalInconsistencyException", &format!("no view is registered for elements of kind {} with identifier {n}", k.unwrap_or_default()));
        return NIL;
    }
    props::store(w, "collectionIdentifier", Kind::Copy, name as u64);
    if string(send(w, "identifier", &[])).is_none_or(|i| i.is_empty()) {
        send(w, "setIdentifier:", &[name as usize]);
    }
    w
}
fn register_maker(v: Id, kind: Option<String>, name: Id, maker: Id) {
    let key = (kind, string(name).unwrap_or_default());
    views(v, |c| if maker.is_null() { drop(c.makers.remove(&key)) } else { drop(c.makers.insert(key, Held::new(maker))) });
}
extern "C-unwind" fn cv_register(v: Id, _: Sel, maker: Id, name: Id) {
    register_maker(v, None, name, maker);
}
extern "C-unwind" fn cv_register_extra(v: Id, _: Sel, maker: Id, kind: Id, name: Id) {
    register_maker(v, string(kind), name, maker);
}
extern "C-unwind" fn cv_new_item(v: Id, _: Sel, o: Id) -> Id {
    let p = send(v, "itemPrototype", &[]);
    if p.is_null() {
        return NIL;
    }
    let c = obuntu_abi_objc::runtime::object_getClass(p) as Id;
    let item = send(send(c, "alloc", &[]), "initWithNibName:bundle:", &[number(p, "nibName"), number(p, "nibBundle")]);
    props::store(item, "collectionView", Kind::Assign, v as u64);
    send(item, "setRepresentedObject:", &[o as usize]);
    item
}

// ---------------------------------------------------------------- Loading and changing

fn drop_all(v: Id) {
    let all = views(v, |c| std::mem::take(&mut c.seen));
    for (k, s) in all {
        retire(v, &k, s, true);
    }
}
extern "C-unwind" fn cv_reload(v: Id, _: Sel) {
    drop_all(v);
    views(v, |c| (c.loaded, c.anchor) = (false, None));
    let l = the_layout(v);
    layout::forget_sizes(l);
    send(l, "invalidateLayout", &[]);
    needs_layout(v);
}
/// How sections and items stood before and after changes: for each now, which it was.
fn changed(before: &[usize], updates: &[Update]) -> Vec<Vec<Option<Path>>> {
    type Items = Vec<Option<Path>>;
    let mut now: Vec<Option<Items>> = before.iter().enumerate().map(|(s, &n)| Some((0..n).map(|i| Some((s, i))).collect())).collect();
    let mut put_sections: Vec<(usize, Items)> = Vec::new();
    let mut put: Vec<(Path, Option<Path>)> = Vec::new();
    // What goes is named by where it was; what comes, by where it will be.
    let mut out: BTreeSet<Path> = BTreeSet::new();
    for u in updates {
        match *u {
            Update::Delete(p) => drop(out.insert(p)),
            Update::Move(from, to) => {
                out.insert(from);
                put.push((to, Some(from)));
            }
            Update::Insert(p) => put.push((p, None)),
            Update::InsertSection(s) => put_sections.push((s, Vec::new())),
            Update::DeleteSection(_) | Update::MoveSection(..) | Update::Reload(_) => {}
        }
    }
    for s in now.iter_mut().flatten() {
        s.retain(|p| p.is_none_or(|p| !out.contains(&p)));
    }
    for u in updates {
        match *u {
            Update::DeleteSection(s) => drop(now.get_mut(s).map(Option::take)),
            Update::MoveSection(from, to) => put_sections.push((to, now.get_mut(from).and_then(Option::take).unwrap_or_default())),
            _ => {}
        }
    }
    let mut now: Vec<Items> = now.into_iter().flatten().collect();
    put_sections.sort_by_key(|s| s.0);
    for (at, s) in put_sections {
        now.insert(at.min(now.len()), s);
    }
    put.sort_by_key(|p| p.0);
    for ((s, i), was) in put {
        if let Some(s) = now.get_mut(s) {
            s.insert(i.min(s.len()), was);
        }
    }
    now
}
fn update(v: Id, u: Update) {
    ensure(v);
    views(v, |c| c.updates.push(u));
    if views(v, |c| c.batch == 0) {
        settle(v);
    }
}
fn settle(v: Id) {
    let (updates, before) = views(v, |c| (std::mem::take(&mut c.updates), c.counts.clone()));
    if updates.is_empty() {
        return;
    }
    let is = changed(&before, &updates);
    let now = ask_counts(v);
    let l = the_layout(v);
    send(l, "prepareForCollectionViewUpdates:", &[array(Vec::new()) as usize]);
    let again: BTreeSet<Path> = updates.iter().filter_map(|u| if let Update::Reload(p) = u { Some(*p) } else { None }).collect();
    let old = views(v, |c| std::mem::take(&mut c.seen));
    // The app and its changes disagree on what there is: all of it is asked for again.
    let agrees = is.iter().map(Vec::len).eq(now.iter().copied());
    let to: HashMap<Path, Path> = if agrees { is.iter().enumerate().flat_map(|(s, l)| l.iter().enumerate().filter_map(move |(i, was)| was.map(|w| (w, (s, i))))).collect() } else { HashMap::new() };
    let mut kept = BTreeMap::new();
    for (k, s) in old {
        match to.get(&k.2) {
            Some(&p) if k.0 == ITEM && !again.contains(&k.2) => drop(kept.insert((k.0, k.1, p), s)),
            _ => retire(v, &k, s, true),
        }
    }
    views(v, |c| {
        c.seen = kept;
        c.counts = now;
        c.loaded = true;
        c.chosen = c.chosen.iter().filter_map(|p| to.get(p).copied()).collect();
        c.anchor = c.anchor.and_then(|p| to.get(&p).copied());
    });
    layout::forget_sizes(l);
    send(l, "invalidateLayout", &[]);
    needs_layout(v);
    send(l, "finalizeCollectionViewUpdates", &[]);
}
fn paths(set: Id) -> Vec<Path> {
    let all = if is_a(set, "NSSet") { send(set, "allObjects", &[]) } else { set };
    let mut p: Vec<Path> = list(all).into_iter().map(path_of).collect();
    p.sort_unstable();
    p
}
fn path_set(p: impl IntoIterator<Item = Path>) -> Id {
    send(class("NSSet"), "setWithArray:", &[array(p.into_iter().map(path_object).collect()) as usize])
}
fn sections(set: Id) -> Vec<usize> {
    let mut out = Vec::new();
    let mut i = if set.is_null() { NOT_FOUND } else { number(set, "firstIndex") };
    while i != NOT_FOUND {
        out.push(i);
        i = send(set, "indexGreaterThanIndex:", &[i]) as usize;
    }
    out
}
fn together(v: Id, all: Vec<Update>) {
    ensure(v);
    views(v, |c| c.batch += 1);
    all.into_iter().for_each(|u| update(v, u));
    if views(v, |c| {
        c.batch -= 1;
        c.batch == 0
    }) {
        settle(v);
    }
}
extern "C-unwind" fn cv_insert(v: Id, _: Sel, p: Id) {
    together(v, paths(p).into_iter().map(Update::Insert).collect());
}
extern "C-unwind" fn cv_delete(v: Id, _: Sel, p: Id) {
    together(v, paths(p).into_iter().map(Update::Delete).collect());
}
extern "C-unwind" fn cv_reload_items(v: Id, _: Sel, p: Id) {
    together(v, paths(p).into_iter().map(Update::Reload).collect());
}
extern "C-unwind" fn cv_move(v: Id, _: Sel, from: Id, to: Id) {
    update(v, Update::Move(path_of(from), path_of(to)));
}
extern "C-unwind" fn cv_insert_sections(v: Id, _: Sel, s: Id) {
    // The items of a new section are not named; they are counted.
    ensure(v);
    let new = sections(s);
    let now = if views(v, |c| c.batch == 0) { ask_counts(v) } else { Vec::new() };
    let mut all: Vec<Update> = new.iter().map(|&s| Update::InsertSection(s)).collect();
    all.extend(new.iter().flat_map(|&s| (0..now.get(s).copied().unwrap_or(0)).map(move |i| Update::Insert((s, i)))));
    together(v, all);
}
extern "C-unwind" fn cv_delete_sections(v: Id, _: Sel, s: Id) {
    together(v, sections(s).into_iter().map(Update::DeleteSection).collect());
}
extern "C-unwind" fn cv_reload_sections(v: Id, s: Sel, set: Id) {
    ensure(v);
    let now = ask_counts(v);
    if now == views(v, |c| c.counts.clone()) {
        let which = sections(set);
        // Their headers go too, and come back new.
        let gone: Vec<(Key, Seen)> = views(v, |c| {
            let out: Vec<Key> = c.seen.keys().filter(|k| which.contains(&k.2 .0)).cloned().collect();
            out.into_iter().filter_map(|k| c.seen.remove(&k).map(|s| (k, s))).collect()
        });
        gone.into_iter().for_each(|(k, s)| retire(v, &k, s, true));
        send(the_layout(v), "invalidateLayout", &[]);
    } else {
        let chosen = views(v, |c| c.chosen.clone());
        cv_reload(v, s);
        views(v, |c| c.chosen = chosen);
    }
}
extern "C-unwind" fn cv_move_section(v: Id, _: Sel, from: usize, to: usize) {
    update(v, Update::MoveSection(from, to));
}
extern "C-unwind" fn cv_batch(v: Id, _: Sel, changes: Id, done: Id) {
    ensure(v);
    views(v, |c| c.batch += 1);
    call(changes, &[]);
    if views(v, |c| {
        c.batch -= 1;
        c.batch == 0
    }) {
        // Sections that came bring what the app now has in them.
        let new: Vec<usize> = views(v, |c| c.updates.iter().filter_map(|u| if let Update::InsertSection(s) = u { Some(*s) } else { None }).collect());
        if !new.is_empty() {
            let now = ask_counts(v);
            views(v, |c| {
                let named: BTreeSet<usize> = c.updates.iter().filter_map(|u| if let Update::Insert(p) = u { Some(p.0) } else { None }).collect();
                let more: Vec<Update> = new.into_iter().filter(|s| !named.contains(s)).flat_map(|s| (0..now.get(s).copied().unwrap_or(0)).map(move |i| Update::Insert((s, i)))).collect();
                c.updates.extend(more);
            });
        }
        settle(v);
    }
    tile(v);
    call(done, &[1]);
}
extern "C-unwind" fn cv_set_source(v: Id, s: Sel, d: Id) {
    props::store(v, "dataSource", Kind::Assign, d as u64);
    cv_reload(v, s);
}
extern "C-unwind" fn cv_set_delegate(v: Id, _: Sel, d: Id) {
    props::store(v, "delegate", Kind::Assign, d as u64);
    // It may have sizes for the items.
    send(the_layout(v), "invalidateLayout", &[]);
}
extern "C-unwind" fn cv_set_content(v: Id, s: Sel, c: Id) {
    props::store(v, "content", Kind::Copy, c as u64);
    cv_reload(v, s);
}
extern "C-unwind" fn cv_layout_of(v: Id, _: Sel) -> Id {
    props::load(v, "collectionViewLayout") as Id
}
extern "C-unwind" fn cv_set_layout(v: Id, _: Sel, l: Id) {
    let old = props::load(v, "collectionViewLayout") as Id;
    if old == l {
        return;
    }
    if !old.is_null() {
        props::store(old, "collectionView", Kind::Assign, 0);
    }
    props::store(v, "collectionViewLayout", Kind::Strong, l as u64);
    if l.is_null() {
        return;
    }
    props::store(l, "collectionView", Kind::Assign, v as u64);
    // What the old one had besides the items may not be in the new one.
    send(l, "invalidateLayout", &[]);
    needs_layout(v);
}
extern "C-unwind" fn cv_layout(v: Id, _: Sel) {
    tile(v);
    let b = send(v, "backgroundView", &[]);
    if !b.is_null() {
        set_view_frame(b, if yes(v, "backgroundViewScrollsWithContent") { view_bounds_rect(v as usize) } else { sight(v) });
    }
}
/// What is seen of a collection view moved, or became more.
pub(crate) fn scrolled(v: Id) {
    if is_a(v, "NSCollectionView") && views(v, |c| c.loaded) {
        cv_layout(v, std::ptr::null());
    }
}

// ---------------------------------------------------------------- What is where

fn attributes_at(v: Id, p: Path) -> Option<Shown> {
    prepared(v);
    let a = send(the_layout(v), "layoutAttributesForItemAtIndexPath:", &[path_object(p) as usize]);
    (!a.is_null()).then(|| shown(a))
}
fn prepared(v: Id) {
    let l = the_layout(v);
    ensure(v);
    if !layout::is_valid(l) {
        layout::prepare(l);
    }
}
fn item_under(v: Id, at: CGPoint) -> Option<Path> {
    prepared(v);
    let l = the_layout(v);
    let mut all: Vec<Shown> = list(ask_with_rect(l, "layoutAttributesForElementsInRect:", CGRect::new(at.x, at.y, 0.5, 0.5))).into_iter().map(shown).filter(|a| a.category == ITEM && !a.hidden && inside(&a.frame, at)).collect();
    all.sort_by_key(|a| a.z);
    all.pop().map(|a| a.path)
}
fn inside(r: &CGRect, p: CGPoint) -> bool {
    p.x >= r.origin.x && p.y >= r.origin.y && p.x < r.origin.x + r.size.width && p.y < r.origin.y + r.size.height
}
fn item(v: Id, p: Path) -> Id {
    views(v, |c| c.seen.get(&(ITEM, None, p)).map_or(NIL, |s| s.element.get()))
}
extern "C-unwind" fn cv_sections(v: Id, _: Sel) -> isize {
    counts(v).len() as isize
}
extern "C-unwind" fn cv_count(v: Id, _: Sel, s: isize) -> isize {
    counts(v).get(s as usize).copied().unwrap_or(0) as isize
}
extern "C-unwind" fn cv_item_at_path(v: Id, _: Sel, p: Id) -> Id {
    item(v, path_of(p))
}
extern "C-unwind" fn cv_item_at(v: Id, _: Sel, i: usize) -> Id {
    item(v, (0, i))
}
extern "C-unwind" fn cv_path_for(v: Id, _: Sel, e: Id) -> Id {
    views(v, |c| c.seen.iter().find(|(k, s)| k.0 == ITEM && s.element.get() == e).map(|(k, _)| k.2)).map_or(NIL, path_object)
}
extern "C-unwind" fn cv_path_at(v: Id, _: Sel, p: CGPoint) -> Id {
    item_under(v, p).map_or(NIL, path_object)
}
extern "C-unwind" fn cv_visible(v: Id, _: Sel) -> Id {
    array(views(v, |c| c.seen.iter().filter(|(k, _)| k.0 == ITEM).map(|(_, s)| s.element.get()).collect()))
}
extern "C-unwind" fn cv_visible_paths(v: Id, _: Sel) -> Id {
    path_set(views(v, |c| c.seen.keys().filter(|k| k.0 == ITEM).map(|k| k.2).collect::<Vec<_>>()))
}
extern "C-unwind" fn cv_extra(v: Id, _: Sel, kind: Id, p: Id) -> Id {
    let (k, p) = (string(kind), path_of(p));
    views(v, |c| c.seen.iter().find(|(q, _)| q.0 != ITEM && q.1 == k && q.2 == p).map_or(NIL, |(_, s)| s.view.get()))
}
extern "C-unwind" fn cv_extras(v: Id, _: Sel, kind: Id) -> Id {
    let k = string(kind);
    array(views(v, |c| c.seen.iter().filter(|(q, _)| q.0 != ITEM && q.1 == k).map(|(_, s)| s.view.get()).collect()))
}
extern "C-unwind" fn cv_extra_paths(v: Id, _: Sel, kind: Id) -> Id {
    let k = string(kind);
    path_set(views(v, |c| c.seen.keys().filter(|q| q.0 != ITEM && q.1 == k).map(|q| q.2).collect::<Vec<_>>()))
}
extern "C-unwind" fn cv_attributes(v: Id, _: Sel, p: Id) -> Id {
    prepared(v);
    send(the_layout(v), "layoutAttributesForItemAtIndexPath:", &[p as usize])
}
extern "C-unwind" fn cv_extra_attributes(v: Id, _: Sel, kind: Id, p: Id) -> Id {
    prepared(v);
    send(the_layout(v), "layoutAttributesForSupplementaryViewOfKind:atIndexPath:", &[kind as usize, p as usize])
}
extern "C-unwind" fn cv_frame(v: Id, _: Sel, i: usize) -> CGRect {
    attributes_at(v, (0, i)).map_or(CGRect::default(), |a| a.frame)
}
extern "C-unwind" fn cv_frame_of(v: Id, s: Sel, i: usize, _: usize) -> CGRect {
    cv_frame(v, s, i)
}
extern "C-unwind" fn cv_scroll_to(v: Id, _: Sel, set: Id, how: usize) {
    scroll_to(v, &paths(set), how);
}
fn scroll_to(v: Id, to: &[Path], how: usize) {
    let mut all: Option<CGRect> = None;
    for a in to.iter().filter_map(|&p| attributes_at(v, p)) {
        let f = a.frame;
        all = Some(all.map_or(f, |r| {
            let (x, y) = (r.origin.x.min(f.origin.x), r.origin.y.min(f.origin.y));
            CGRect::new(x, y, (r.origin.x + r.size.width).max(f.origin.x + f.size.width) - x, (r.origin.y + r.size.height).max(f.origin.y + f.size.height) - y)
        }));
    }
    let Some(r) = all else { return };
    // The view has to be as large as its items before it can be moved to them.
    tile(v);
    const TOP: usize = 1;
    const MIDDLE: usize = 2;
    const BOTTOM: usize = 4;
    const LEFT: usize = 8;
    const CENTRE: usize = 16;
    const RIGHT: usize = 32;
    let up = view(v).map_or(0, |v| v.superview) as Id;
    if !is_a(up, "NSClipView") {
        return;
    }
    let seen = sight(v);
    let along = |near: bool, middle: bool, far: bool, at: f64, long: f64, from: f64, room: f64| match () {
        () if near => from,
        () if middle => from + (long - room) * 0.5,
        () if far => from + long - room,
        () if from < at => from,
        () if from + long > at + room => (from + long - room).min(from),
        () => at,
    };
    let to = CGPoint {
        x: along(how & LEFT != 0, how & CENTRE != 0, how & RIGHT != 0, seen.origin.x, r.size.width, r.origin.x, seen.size.width),
        y: along(how & TOP != 0, how & MIDDLE != 0, how & BOTTOM != 0, seen.origin.y, r.size.height, r.origin.y, seen.size.height),
    };
    let at = crate::views::convert_point(to, v as usize, up as usize);
    crate::scrolling::scroll_clip_to(up, at);
}

// ---------------------------------------------------------------- Selection

fn set_highlight(v: Id, p: &BTreeSet<Path>, state: usize) {
    for e in p.iter().map(|&p| item(v, p)).filter(|e| !e.is_null()) {
        if number(e, "highlightState") != state {
            send(e, "setHighlightState:", &[state]);
        }
    }
    let (d, m) = (delegate(v), "collectionView:didChangeItemsAtIndexPaths:toHighlightState:");
    if !p.is_empty() && responds(d, m) {
        send(d, m, &[v as usize, path_set(p.iter().copied()) as usize, state]);
    }
}
fn choose(v: Id, mut new: BTreeSet<Path>, by_user: bool) {
    let old = views(v, |c| c.chosen.clone());
    let d = delegate(v);
    let (mut come, mut go): (BTreeSet<Path>, BTreeSet<Path>) = (new.difference(&old).copied().collect(), old.difference(&new).copied().collect());
    if by_user {
        let ask = |m: &str, p: &BTreeSet<Path>| if !p.is_empty() && responds(d, m) { paths(send(d, m, &[v as usize, path_set(p.iter().copied()) as usize])).into_iter().collect() } else { p.clone() };
        come = ask("collectionView:shouldSelectItemsAtIndexPaths:", &come);
        go = ask("collectionView:shouldDeselectItemsAtIndexPaths:", &go);
        new = old.difference(&go).copied().chain(come.iter().copied()).collect();
        if new.is_empty() && !old.is_empty() && !yes(v, "allowsEmptySelection") {
            return;
        }
    }
    if new == old {
        return;
    }
    for k in ["selectionIndexPaths", "selectionIndexes"] {
        send(v, "willChangeValueForKey:", &[text(k) as usize]);
    }
    views(v, |c| c.chosen = new.clone());
    for (set, on) in [(&go, false), (&come, true)] {
        for e in set.iter().map(|&p| item(v, p)).filter(|e| !e.is_null()) {
            send(e, "setSelected:", &[on as usize]);
            mark_window_of_view_dirty(send(e, "view", &[]) as usize);
        }
    }
    for k in ["selectionIndexes", "selectionIndexPaths"] {
        send(v, "didChangeValueForKey:", &[text(k) as usize]);
    }
    if by_user {
        for (set, m) in [(&go, "collectionView:didDeselectItemsAtIndexPaths:"), (&come, "collectionView:didSelectItemsAtIndexPaths:")] {
            if !set.is_empty() && responds(d, m) {
                send(d, m, &[v as usize, path_set(set.iter().copied()) as usize]);
            }
        }
    }
}
extern "C-unwind" fn cv_chosen(v: Id, _: Sel) -> Id {
    path_set(views(v, |c| c.chosen.clone()))
}
extern "C-unwind" fn cv_set_chosen(v: Id, _: Sel, p: Id) {
    ensure(v);
    choose(v, paths(p).into_iter().collect(), false);
}
extern "C-unwind" fn cv_chosen_indexes(v: Id, _: Sel) -> Id {
    let s = send(class("NSMutableIndexSet"), "indexSet", &[]);
    for (_, i) in views(v, |c| c.chosen.clone()).into_iter().filter(|p| p.0 == 0) {
        send(s, "addIndex:", &[i]);
    }
    s
}
extern "C-unwind" fn cv_set_chosen_indexes(v: Id, _: Sel, s: Id) {
    ensure(v);
    choose(v, sections(s).into_iter().map(|i| (0, i)).collect(), false);
}
extern "C-unwind" fn cv_select(v: Id, _: Sel, p: Id, how: usize) {
    ensure(v);
    let p = paths(p);
    let mut new = if yes(v, "allowsMultipleSelection") { views(v, |c| c.chosen.clone()) } else { BTreeSet::new() };
    new.extend(p.iter().copied());
    choose(v, new, false);
    views(v, |c| c.anchor = p.first().copied().or(c.anchor));
    if how != 0 {
        scroll_to(v, &p, how);
    }
}
extern "C-unwind" fn cv_deselect(v: Id, _: Sel, p: Id) {
    let gone: BTreeSet<Path> = paths(p).into_iter().collect();
    choose(v, views(v, |c| c.chosen.difference(&gone).copied().collect()), false);
}
fn every(v: Id) -> BTreeSet<Path> {
    counts(v).into_iter().enumerate().flat_map(|(s, n)| (0..n).map(move |i| (s, i))).collect()
}
extern "C-unwind" fn cv_select_all(v: Id, _: Sel, _: Id) {
    if yes(v, "isSelectable") && yes(v, "allowsMultipleSelection") {
        choose(v, every(v), true);
    }
}
extern "C-unwind" fn cv_deselect_all(v: Id, _: Sel, _: Id) {
    choose(v, BTreeSet::new(), true);
}

const SHIFT: usize = 1 << 17;
const COMMAND: usize = 1 << 20;
extern "C-unwind" fn cv_down(v: Id, _: Sel, event: Id) {
    let at = crate::indicators::pointer(v, event);
    let w = send(v, "window", &[]);
    if yes(v, "acceptsFirstResponder") {
        send(w, "makeFirstResponder:", &[v as usize]);
    }
    if !yes(v, "isSelectable") {
        return;
    }
    let under = item_under(v, at);
    let (chosen, anchor) = views(v, |c| (c.chosen.clone(), c.anchor));
    let (flags, many) = (number(event, "modifierFlags"), yes(v, "allowsMultipleSelection"));
    let Some(p) = under else {
        let keep = if many && flags & (SHIFT | COMMAND) != 0 { chosen } else { BTreeSet::new() };
        if yes(v, "allowsEmptySelection") {
            choose(v, keep.clone(), true);
        }
        if many {
            views(v, |c| c.band = Some((at, keep)));
        }
        return;
    };
    let mut new = chosen.clone();
    if many && flags & SHIFT != 0 && anchor.is_some() {
        let a = anchor.unwrap_or(p);
        new = every(v).range(a.min(p)..=a.max(p)).copied().collect();
    } else {
        if flags & COMMAND != 0 {
            if !new.remove(&p) {
                if !many {
                    new.clear();
                }
                new.insert(p);
            }
        } else if !(chosen.len() > 1 && chosen.contains(&p)) {
            new = BTreeSet::from([p]);
        }
        views(v, |c| c.anchor = Some(p));
    }
    const SELECTING: usize = 1;
    let coming: BTreeSet<Path> = new.difference(&chosen).copied().collect();
    set_highlight(v, &coming, SELECTING);
    views(v, |c| c.pressed = Some(p));
    with::<Pair, _>(props::companion::<Pair>(v, "pressedAt"), |x| x.0 = CGSize { width: at.x, height: at.y });
    choose(v, new, true);
    set_highlight(v, &coming, 0);
}
/// The items that were pressed are taken along, if the app has something to give for them.
fn take_along(v: Id, event: Id) {
    let p = crate::indicators::pointer(v, event);
    let from = with::<Pair, _>(props::companion::<Pair>(v, "pressedAt"), |p| p.0);
    let Some(on) = views(v, |c| c.pressed) else { return };
    if !crate::dragging::far(CGPoint { x: from.width, y: from.height }, p) {
        return;
    }
    let chosen = views(v, |c| c.chosen.clone());
    let which = if chosen.contains(&on) { chosen } else { BTreeSet::from([on]) };
    let (d, may) = (delegate(v), "collectionView:canDragItemsAtIndexPaths:withEvent:");
    if responds(d, may) && !asks(d, may, &[v as usize, path_set(which.iter().copied()) as usize, event as usize]) {
        return;
    }
    let shown = |p: Path| {
        let i = item(v, p);
        if i.is_null() { NIL } else { send(i, "view", &[]) }
    };
    let m = "collectionView:pasteboardWriterForItemAtIndexPath:";
    let mut started = false;
    if responds(d, m) {
        let items: Vec<Id> = which.iter().filter_map(|&p| {
            let w = send(d, m, &[v as usize, path_object(p) as usize]);
            (!w.is_null()).then(|| crate::dragging::item_for(w, shown(p), v))
        }).collect();
        started = !items.is_empty();
        if started {
            views(v, |c| (c.dragged, c.pressed) = (which.clone(), None));
            crate::dragging::begin(v, array(items), event, v);
        }
    }
    let m = "collectionView:writeItemsAtIndexPaths:toPasteboard:";
    if !started && responds(d, m) && asks(d, m, &[v as usize, path_set(which.iter().copied()) as usize, crate::dragging::fresh_board() as usize]) {
        views(v, |c| (c.dragged, c.pressed) = (which.clone(), None));
        let all: Vec<Id> = which.iter().map(|&p| shown(p)).filter(|s| !s.is_null()).collect();
        crate::dragging::begin_written(v, &all, event, v);
    }
}
extern "C-unwind" fn cv_drag_mask(v: Id, _: Sel, _session: Id, inside: usize) -> usize {
    if inside != 0 { props::load_or(v, "dragMaskInside", crate::dragging::EVERY as u64) as usize } else { props::load(v, "dragMaskOutside") as usize }
}
extern "C-unwind" fn cv_set_drag_mask(v: Id, _: Sel, mask: usize, inside: bool) {
    props::store(v, if inside { "dragMaskInside" } else { "dragMaskOutside" }, Kind::Int, mask as u64);
}
fn tell_drag(v: Id, m: &str, session: Id, p: CGPoint, last: u64) {
    let d = delegate(v);
    if responds(d, m) {
        obuntu_abi_darwin::guest_call::call_c_fp(method(d, m), &[d as u64, intern_sel(m) as u64, v as u64, session as u64, last], &[p.x, p.y]);
    }
}
extern "C-unwind" fn cv_drag_begins(v: Id, _: Sel, session: Id, p: CGPoint) {
    let which = path_set(views(v, |c| c.dragged.clone()));
    tell_drag(v, "collectionView:draggingSession:willBeginAtPoint:forItemsAtIndexPaths:", session, p, which as u64);
}
extern "C-unwind" fn cv_drag_ends(v: Id, _: Sel, session: Id, p: CGPoint, does: usize) {
    tell_drag(v, "collectionView:draggingSession:endedAtPoint:dragOperation:", session, p, does as u64);
}
/// Where something would be dropped: an item, and whether on it or before it.
fn drop_at(v: Id, p: CGPoint) -> (Path, bool) {
    if let Some(on) = item_under(v, p) {
        let f = attributes_at(v, on).map_or(CGRect::default(), |a| a.frame);
        let part = (p.x - f.origin.x) / f.size.width.max(1.0);
        return match part {
            x if x < 0.25 => (on, false),
            x if x > 0.75 => ((on.0, on.1 + 1), false),
            _ => (on, true),
        };
    }
    // Beside the items it goes before the one that is nearest, or at the end.
    let near = attributes_near(v, p);
    near.map_or_else(|| (counts(v).iter().enumerate().next_back().map_or((0, 0), |(s, &n)| (s, n)), false), |a| ((a.path.0, a.path.1 + (p.x > a.frame.origin.x + a.frame.size.width * 0.5) as usize), false))
}
fn attributes_near(v: Id, p: CGPoint) -> Option<Shown> {
    let around = CGRect::new(p.x - 120.0, p.y - 40.0, 240.0, 80.0);
    let far = |a: &Shown| (a.frame.origin.x + a.frame.size.width * 0.5 - p.x).hypot(a.frame.origin.y + a.frame.size.height * 0.5 - p.y);
    list(ask_with_rect(the_layout(v), "layoutAttributesForElementsInRect:", around)).into_iter().map(shown).filter(|a| a.category == ITEM).min_by(|a, b| far(a).total_cmp(&far(b)))
}
fn show_drop(v: Id, at: Option<(Path, bool)>) {
    let Some((p, on)) = at else { return crate::dragging::mark(v, None) };
    let frame = |p: Path| attributes_at(v, p).map(|a| a.frame);
    let line = |x: f64, f: CGRect| CGRect::new(x - 1.0, f.origin.y, 2.0, f.size.height);
    let place = match (on, frame(p)) {
        (true, Some(f)) => Some((f, true)),
        (false, Some(f)) => Some((line(f.origin.x - 2.0, f), false)),
        // After the last is behind the one before it.
        _ => p.1.checked_sub(1).and_then(|i| frame((p.0, i))).map(|f| (line(f.origin.x + f.size.width + 2.0, f), false)),
    };
    crate::dragging::mark(v, place);
}
extern "C-unwind" fn cv_drop_over(v: Id, _: Sel, info: Id) -> usize {
    let at = drop_at(v, crate::dragging::place_in(info, v));
    let (d, m) = (delegate(v), "collectionView:validateDrop:proposedIndexPath:dropOperation:");
    if !responds(d, m) {
        return 0;
    }
    // The app may put another place in the ones it is given.
    let mut path = path_object(at.0);
    let mut how = !at.1 as isize;
    let does = obuntu_abi_darwin::guest_call::call_c(method(d, m), &[d as u64, intern_sel(m) as u64, v as u64, info as u64, &mut path as *mut Id as u64, &mut how as *mut isize as u64]) as usize;
    let at = (path_of(path), how == 0);
    views(v, |c| c.drop = Some(at));
    show_drop(v, Some(at).filter(|_| does != 0));
    does
}
extern "C-unwind" fn cv_drop_leaves(v: Id, _: Sel, _: Id) {
    views(v, |c| c.drop = None);
    show_drop(v, None);
}
extern "C-unwind" fn cv_drop(v: Id, _: Sel, info: Id) -> bool {
    let at = views(v, |c| c.drop.take());
    show_drop(v, None);
    let (Some((p, on)), d, m) = (at, delegate(v), "collectionView:acceptDrop:indexPath:dropOperation:") else { return false };
    responds(d, m) && obuntu_abi_darwin::guest_call::call_c(method(d, m), &[d as u64, intern_sel(m) as u64, v as u64, info as u64, path_object(p) as u64, !on as u64]) & 0xff != 0
}
extern "C-unwind" fn cv_drag(v: Id, _: Sel, event: Id) {
    if views(v, |c| c.band.is_none()) {
        return take_along(v, event);
    }
    let Some((from, before)) = views(v, |c| c.band.clone()) else { return };
    send(v, "autoscroll:", &[event as usize]);
    let at = crate::indicators::pointer(v, event);
    let r = CGRect::new(from.x.min(at.x), from.y.min(at.y), (from.x - at.x).abs().max(1.0), (from.y - at.y).abs().max(1.0));
    let known = props::load(v, "bandView") as Id;
    let band = if known.is_null() {
        let b = new("_ObuntuBandView");
        store().lock().unwrap().views.insert(b as usize, ViewState::new(ViewKind::Plain, r));
        props::store(v, "bandView", Kind::Strong, b as u64);
        view_add_subview(v, b);
        b
    } else {
        known
    };
    set_view_frame(band, r);
    let mut now = before;
    now.extend(list(ask_with_rect(the_layout(v), "layoutAttributesForElementsInRect:", r)).into_iter().map(shown).filter(|a| a.category == ITEM && !a.hidden).map(|a| a.path));
    choose(v, now, true);
    mark_window_of_view_dirty(v as usize);
}
extern "C-unwind" fn cv_up(v: Id, _: Sel, event: Id) {
    let band = views(v, |c| c.band.take());
    let known = props::load(v, "bandView") as Id;
    if !known.is_null() {
        send(known, "removeFromSuperview", &[]);
        props::store(v, "bandView", Kind::Strong, 0);
    }
    let Some(p) = views(v, |c| c.pressed.take()) else { return };
    // One of several that were chosen is chosen alone when it is let go of.
    let at = crate::indicators::pointer(v, event);
    if band.is_none() && number(event, "modifierFlags") & (SHIFT | COMMAND) == 0 && item_under(v, at) == Some(p) && views(v, |c| c.chosen.len() > 1) {
        choose(v, BTreeSet::from([p]), true);
    }
}
extern "C-unwind" fn band_draw(b: Id, _: Sel, _: CGRect) {
    let Some(c) = context() else { return };
    let r = view_bounds_rect(b as usize);
    let accent = colour(send(class("NSColor"), "controlAccentColor", &[]));
    c.gstate.fill_color = [accent[0], accent[1], accent[2], 0.2];
    c.fill_rect(r);
    c.gstate.fill_color = [accent[0], accent[1], accent[2], 0.8];
    let (w, h) = (r.size.width, r.size.height);
    for e in [CGRect::new(0.0, 0.0, w, 1.0), CGRect::new(0.0, h - 1.0, w, 1.0), CGRect::new(0.0, 0.0, 1.0, h), CGRect::new(w - 1.0, 0.0, 1.0, h)] {
        c.fill_rect(e);
    }
}
/// The item one step away: the next or the one before in order, or the nearest above or below.
fn step(v: Id, from: Path, dx: isize, dy: isize) -> Option<Path> {
    if dy == 0 {
        let all = every(v);
        return if dx > 0 { all.range((from.0, from.1 + 1)..).next().copied() } else { all.range(..from).next_back().copied() };
    }
    let f = attributes_at(v, from)?.frame;
    let seen = sight(v).size;
    let far = seen.height * 2.0 + f.size.height;
    let r = if dy > 0 { CGRect::new(-1e6, f.origin.y + f.size.height, 2e6, far) } else { CGRect::new(-1e6, f.origin.y - far, 2e6, far) };
    let middle = |r: &CGRect| (r.origin.x + r.size.width * 0.5, r.origin.y + r.size.height * 0.5);
    let (x, y) = middle(&f);
    list(ask_with_rect(the_layout(v), "layoutAttributesForElementsInRect:", r))
        .into_iter()
        .map(shown)
        .filter(|a| a.category == ITEM && a.path != from && (middle(&a.frame).1 - y) * dy as f64 > 1.0)
        .min_by(|a, b| {
            let away = |a: &Shown| (middle(&a.frame).1 - y).abs() * 4.0 + (middle(&a.frame).0 - x).abs();
            away(a).total_cmp(&away(b))
        })
        .map(|a| a.path)
}
fn go(v: Id, dx: isize, dy: isize, extend: bool) {
    if !yes(v, "isSelectable") {
        return;
    }
    let (chosen, anchor) = views(v, |c| (c.chosen.clone(), c.anchor));
    let every_one = every(v);
    let lead = props::load(v, "leadAt") as Id;
    let from = if extend && !lead.is_null() { Some(path_of(lead)) } else { if dx + dy > 0 { chosen.last() } else { chosen.first() }.copied() };
    let to = match from.filter(|p| every_one.contains(p)) {
        Some(p) => step(v, p, dx, dy),
        None => if dx + dy > 0 { every_one.first() } else { every_one.last() }.copied(),
    };
    let Some(to) = to else { return };
    let new = match anchor {
        Some(a) if extend && yes(v, "allowsMultipleSelection") => every_one.range(a.min(to)..=a.max(to)).copied().collect(),
        _ => {
            views(v, |c| c.anchor = Some(to));
            BTreeSet::from([to])
        }
    };
    props::store(v, "leadAt", Kind::Strong, path_object(to) as u64);
    choose(v, new, true);
    scroll_to(v, &[to], 0);
}
extern "C-unwind" fn cv_go<const X: isize, const Y: isize, const MORE: bool>(v: Id, _: Sel, _: Id) {
    go(v, X, Y, MORE);
}
extern "C-unwind" fn cv_key(v: Id, _: Sel, event: Id) {
    send(v, "interpretKeyEvents:", &[array(vec![event]) as usize]);
}
extern "C-unwind" fn answers_yes(_: Id, _: Sel) -> bool {
    true
}
extern "C-unwind" fn cv_accepts(v: Id, _: Sel) -> bool {
    yes(v, "isSelectable")
}
extern "C-unwind" fn cv_is_first(v: Id, _: Sel) -> bool {
    let w = send(v, "window", &[]);
    !w.is_null() && send(w, "firstResponder", &[]) == v
}
/// A section that scrolls across takes the wheel that way; the rest is the scroll view's.
extern "C-unwind" fn cv_wheel(v: Id, _: Sel, event: Id) {
    let at = crate::indicators::pointer(v, event);
    let l = the_layout(v);
    let section = layout::lane_at(l, at);
    let (mut x, y) = (asks_real(event, "scrollingDeltaX"), asks_real(event, "scrollingDeltaY"));
    if number(event, "modifierFlags") & SHIFT != 0 && x == 0.0 {
        x = y;
    }
    let by = if yes(event, "hasPreciseScrollingDeltas") { 1.0 } else { 16.0 };
    let sideways = number(l, "scrollDirection") == 1;
    let (own, other) = if sideways { (y, x) } else { (x, y) };
    if let Some(s) = section.filter(|_| own.abs() > other.abs() || own == other && own != 0.0) {
        if layout::ride(l, s, -own * by) {
            tile(v);
        }
        return;
    }
    let next = send(v, "nextResponder", &[]);
    if !next.is_null() {
        send(next, "scrollWheel:", &[event as usize]);
    }
}
extern "C-unwind" fn cv_fold(v: Id, _: Sel, sender: Id) {
    // The header the button is in says which section.
    let mut w = sender as usize;
    while w != 0 {
        if let Some(s) = views(v, |c| c.seen.iter().find(|(k, s)| k.0 != ITEM && s.view.get() as usize == w).map(|(k, _)| k.2 .0)) {
            let l = the_layout(v);
            if responds(l, "collapseSectionAtIndex:") {
                let folded = asks(l, "sectionAtIndexIsCollapsed:", &[s]);
                send(l, if folded { "expandSectionAtIndex:" } else { "collapseSectionAtIndex:" }, &[s]);
            }
            return;
        }
        w = view(w as Id).map_or(0, |v| v.superview);
    }
}

// ---------------------------------------------------------------- Looks

extern "C-unwind" fn cv_draw(v: Id, _: Sel, _: CGRect) {
    let Some(c) = context() else { return };
    let colors = list(send(v, "backgroundColors", &[]));
    let b = view_bounds_rect(v as usize);
    match colors[..] {
        [] => {}
        [one] => {
            c.gstate.fill_color = colour(one);
            c.fill_rect(b);
        }
        // Several go line by line.
        _ => {
            let mut tops: Vec<(f64, f64)> = views(v, |c| c.seen.iter().filter(|(k, _)| k.0 == ITEM).map(|(_, s)| s.view.get()).collect::<Vec<_>>()).into_iter().filter_map(view).map(|v| (v.frame.origin.y, v.frame.size.height)).collect();
            tops.sort_by(|a, b| a.0.total_cmp(&b.0));
            tops.dedup_by(|a, b| (a.0 - b.0).abs() < 1.0);
            for (i, (y, h)) in tops.into_iter().enumerate() {
                c.gstate.fill_color = colour(colors[i % colors.len()]);
                c.fill_rect(CGRect::new(b.origin.x, y, b.size.width, h));
            }
        }
    }
}
extern "C-unwind" fn cv_set_background(v: Id, _: Sel, w: Id) {
    let old = props::load(v, "backgroundView") as Id;
    if !old.is_null() {
        send(old, "removeFromSuperview", &[]);
    }
    props::store(v, "backgroundView", Kind::Strong, w as u64);
    if !w.is_null() {
        view_add_subview(v, w);
        if let Some(s) = store().lock().unwrap().views.get_mut(&(v as usize)) {
            s.subviews.sort_by_key(|&s| s != w as usize);
        }
        needs_layout(v);
    }
}
extern "C-unwind" fn cv_pair<const MOST: bool>(v: Id, _: Sel) -> CGSize {
    with::<Pair, _>(props::companion::<Pair>(v, if MOST { "maxItemSize" } else { "minItemSize" }), |p| p.0)
}
extern "C-unwind" fn cv_set_pair<const MOST: bool>(v: Id, _: Sel, s: CGSize) {
    with::<Pair, _>(props::companion::<Pair>(v, if MOST { "maxItemSize" } else { "minItemSize" }), |p| p.0 = s);
    let l = props::load(v, "collectionViewLayout") as Id;
    if is_a(l, "NSCollectionViewGridLayout") {
        let f = method(l, if MOST { "setMaximumItemSize:" } else { "setMinimumItemSize:" });
        obuntu_abi_darwin::guest_call::call_c_fp(f, &[l as u64, 0], &[s.width, s.height]);
    }
}

// ---------------------------------------------------------------- NSCollectionViewItem

extern "C-unwind" fn it_preferred(i: Id, _: Sel, a: Id) -> Id {
    let w = send(i, "view", &[]);
    let (f, own) = (fitting(w), shown(a).frame);
    let or = |a: f64, b: f64| if a > 0.0 { a } else { b };
    layout::set_frame_of(a, CGRect::new(own.origin.x, own.origin.y, or(f.width, own.size.width), or(f.height, own.size.height)));
    a
}
extern "C-unwind" fn it_nothing(_: Id, _: Sel) {}
extern "C-unwind" fn it_apply(_: Id, _: Sel, _: Id) {}
extern "C-unwind" fn it_copy(i: Id, _: Sel, _: usize) -> Id {
    let c = obuntu_abi_objc::runtime::object_getClass(i) as Id;
    send(send(c, "alloc", &[]), "initWithNibName:bundle:", &[number(i, "nibName"), number(i, "nibBundle")])
}

// ---------------------------------------------------------------- Interface files

pub(crate) fn from_nib(archive: &crate::nib::NibArchive<'_>, known: &HashMap<usize, Id>) {
    for (&i, &v) in known.iter().filter(|(_, v)| is_a(**v, "NSCollectionView")) {
        let core = archive.resolve_obj_field(i, "NSCollectionViewCore");
        let on = |i: usize, k: &str| archive.resolve_bool_field(i, k);
        // It can be chosen from only where the file says so.
        for (k, name) in [("selectable", "NSSelectable"), ("allowsMultipleSelection", "NSAllowsMultipleSelection")] {
            props::store(v, k, Kind::Int, on(i, name).unwrap_or(false) as u64);
        }
        if on(i, "NSAllowsEmptySelection") == Some(false) {
            props::store(v, "allowsEmptySelection", Kind::Int, 0);
        }
        if let Some(a) = archive.resolve_obj_field(i, "NSBackgroundColors") {
            let colors: Vec<Id> = archive.resolve_array_objs(a).into_iter().map(|c| crate::cells::color_in(archive, known, c)).filter(|c| !c.is_null()).collect();
            props::store(v, "backgroundColors", Kind::Copy, array(colors) as u64);
        }
        for (k, name) in [("maxNumberOfColumns", "NSMaxNumberOfGridColumns"), ("maxNumberOfRows", "NSMaxNumberOfGridRows")] {
            props::store(v, k, Kind::Int, archive.resolve_int_field(i, name).unwrap_or(0).max(0) as u64);
        }
        if let Some(l) = core.and_then(|c| archive.resolve_obj_field(c, "UICollectionLayout")) {
            cv_set_layout(v, std::ptr::null(), layout::from_nib(archive, l));
        }
    }
}

pub(crate) fn register() {
    use obuntu_abi_foundation::payload::{override_method, subclass};
    let replace = |c: Id, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    layout::register();
    let v = class("NSCollectionView");
    for (k, kind, usual) in [
        ("prefetchDataSource", Kind::Assign, 0),
        ("itemPrototype", Kind::Strong, 0),
        ("content", Kind::Copy, 0),
        ("backgroundColors", Kind::Copy, 0),
        ("backgroundView", Kind::Strong, 0),
        ("backgroundViewScrollsWithContent", Kind::Int, 0),
        ("allowsMultipleSelection", Kind::Int, 0),
        ("allowsEmptySelection", Kind::Int, 1),
        ("maxNumberOfRows", Kind::Int, 0),
        ("maxNumberOfColumns", Kind::Int, 0),
        ("dataSource", Kind::Assign, 0),
        ("delegate", Kind::Assign, 0),
    ] {
        props::property(v as *mut _, k, kind, None, usual);
    }
    props::bool_is_properties(v as *mut _, &[("selectable", false)]);
    replace(v, &[
        ("isFlipped", answers_yes as P),
        ("drawRect:", cv_draw as P),
        ("layout", cv_layout as P),
        ("dataSource", get_source as P),
        ("delegate", get_delegate as P),
        ("setDataSource:", cv_set_source as P),
        ("setDelegate:", cv_set_delegate as P),
        ("setContent:", cv_set_content as P),
        ("collectionViewLayout", cv_layout_of as P),
        ("setCollectionViewLayout:", cv_set_layout as P),
        ("setBackgroundView:", cv_set_background as P),
        ("minItemSize", cv_pair::<false> as P),
        ("maxItemSize", cv_pair::<true> as P),
        ("setMinItemSize:", cv_set_pair::<false> as P),
        ("setMaxItemSize:", cv_set_pair::<true> as P),
        ("reloadData", cv_reload as P),
        ("reloadSections:", cv_reload_sections as P),
        ("reloadItemsAtIndexPaths:", cv_reload_items as P),
        ("insertItemsAtIndexPaths:", cv_insert as P),
        ("deleteItemsAtIndexPaths:", cv_delete as P),
        ("moveItemAtIndexPath:toIndexPath:", cv_move as P),
        ("insertSections:", cv_insert_sections as P),
        ("deleteSections:", cv_delete_sections as P),
        ("moveSection:toSection:", cv_move_section as P),
        ("performBatchUpdates:completionHandler:", cv_batch as P),
        ("registerClass:forItemWithIdentifier:", cv_register as P),
        ("registerNib:forItemWithIdentifier:", cv_register as P),
        ("registerClass:forSupplementaryViewOfKind:withIdentifier:", cv_register_extra as P),
        ("registerNib:forSupplementaryViewOfKind:withIdentifier:", cv_register_extra as P),
        ("makeItemWithIdentifier:forIndexPath:", cv_make_item as P),
        ("makeSupplementaryViewOfKind:withIdentifier:forIndexPath:", cv_make_extra as P),
        ("newItemForRepresentedObject:", cv_new_item as P),
        ("numberOfSections", cv_sections as P),
        ("numberOfItemsInSection:", cv_count as P),
        ("itemAtIndex:", cv_item_at as P),
        ("itemAtIndexPath:", cv_item_at_path as P),
        ("indexPathForItem:", cv_path_for as P),
        ("indexPathForItemAtPoint:", cv_path_at as P),
        ("visibleItems", cv_visible as P),
        ("indexPathsForVisibleItems", cv_visible_paths as P),
        ("supplementaryViewForElementKind:atIndexPath:", cv_extra as P),
        ("visibleSupplementaryViewsOfKind:", cv_extras as P),
        ("indexPathsForVisibleSupplementaryElementsOfKind:", cv_extra_paths as P),
        ("layoutAttributesForItemAtIndexPath:", cv_attributes as P),
        ("layoutAttributesForSupplementaryElementOfKind:atIndexPath:", cv_extra_attributes as P),
        ("frameForItemAtIndex:", cv_frame as P),
        ("frameForItemAtIndex:withNumberOfItems:", cv_frame_of as P),
        ("scrollToItemsAtIndexPaths:scrollPosition:", cv_scroll_to as P),
        ("selectionIndexPaths", cv_chosen as P),
        ("setSelectionIndexPaths:", cv_set_chosen as P),
        ("selectionIndexes", cv_chosen_indexes as P),
        ("setSelectionIndexes:", cv_set_chosen_indexes as P),
        ("selectItemsAtIndexPaths:scrollPosition:", cv_select as P),
        ("deselectItemsAtIndexPaths:", cv_deselect as P),
        ("selectAll:", cv_select_all as P),
        ("deselectAll:", cv_deselect_all as P),
        ("toggleSectionCollapse:", cv_fold as P),
        ("mouseDown:", cv_down as P),
        ("mouseDragged:", cv_drag as P),
        ("draggingSession:sourceOperationMaskForDraggingContext:", cv_drag_mask as P),
        ("setDraggingSourceOperationMask:forLocal:", cv_set_drag_mask as P),
        ("draggingSession:willBeginAtPoint:", cv_drag_begins as P),
        ("draggingSession:endedAtPoint:operation:", cv_drag_ends as P),
        ("draggingEntered:", cv_drop_over as P),
        ("draggingUpdated:", cv_drop_over as P),
        ("draggingExited:", cv_drop_leaves as P),
        ("performDragOperation:", cv_drop as P),
        ("mouseUp:", cv_up as P),
        ("keyDown:", cv_key as P),
        ("scrollWheel:", cv_wheel as P),
        ("acceptsFirstResponder", cv_accepts as P),
        ("isFirstResponder", cv_is_first as P),
        ("moveLeft:", cv_go::<-1, 0, false> as P),
        ("moveRight:", cv_go::<1, 0, false> as P),
        ("moveUp:", cv_go::<0, -1, false> as P),
        ("moveDown:", cv_go::<0, 1, false> as P),
        ("moveLeftAndModifySelection:", cv_go::<-1, 0, true> as P),
        ("moveRightAndModifySelection:", cv_go::<1, 0, true> as P),
        ("moveUpAndModifySelection:", cv_go::<0, -1, true> as P),
        ("moveDownAndModifySelection:", cv_go::<0, 1, true> as P),
    ]);
    let i = subclass("NSCollectionViewItem", "NSViewController");
    for (k, kind) in [("collectionView", Kind::Assign), ("imageView", Kind::Assign), ("textField", Kind::Assign), ("highlightState", Kind::Int)] {
        props::property(i as *mut _, k, kind, None, 0);
    }
    props::bool_is_properties(i as *mut _, &[("selected", false)]);
    replace(i, &[("preferredLayoutAttributesFittingAttributes:", it_preferred as P), ("prepareForReuse", it_nothing as P), ("applyLayoutAttributes:", it_apply as P), ("copyWithZone:", it_copy as P)]);
    let b = subclass("_ObuntuBandView", "NSView");
    replace(b, &[("drawRect:", band_draw as P)]);
}
extern "C-unwind" fn get_source(v: Id, _: Sel) -> Id {
    source(v)
}
extern "C-unwind" fn get_delegate(v: Id, _: Sel) -> Id {
    delegate(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collection_layout::HEADER;
    use std::sync::Mutex;

    static MODEL: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    static TOLD: Mutex<Vec<String>> = Mutex::new(Vec::new());
    /// They share what they show, so they go one after another.
    static ONE: Mutex<()> = Mutex::new(());

    extern "C-unwind" fn how_many(_: Id, _: Sel, _: Id) -> usize {
        MODEL.lock().unwrap().len()
    }
    extern "C-unwind" fn how_many_in(_: Id, _: Sel, _: Id, s: usize) -> usize {
        MODEL.lock().unwrap()[s]
    }
    extern "C-unwind" fn the_item(_: Id, _: Sel, v: Id, p: Id) -> Id {
        let i = send(v, "makeItemWithIdentifier:forIndexPath:", &[text("cell") as usize, p as usize]);
        let (s, n) = path_of(p);
        send(i, "setTitle:", &[text(&format!("{s}.{n}")) as usize]);
        i
    }
    extern "C-unwind" fn the_header(_: Id, _: Sel, v: Id, kind: Id, p: Id) -> Id {
        send(v, "makeSupplementaryViewOfKind:withIdentifier:forIndexPath:", &[kind as usize, text("head") as usize, p as usize])
    }
    extern "C-unwind" fn chose(_: Id, _: Sel, _: Id, p: Id) {
        TOLD.lock().unwrap().push(format!("{:?}", paths(p)));
    }
    fn shown_with(l: Id, model: &[usize]) -> Id {
        crate::init_appkit_classes();
        *MODEL.lock().unwrap() = model.to_vec();
        let c = obuntu_abi_foundation::payload::subclass("TestCollection", "NSObject");
        methods(c, &[
            ("numberOfSectionsInCollectionView:", how_many as P),
            ("collectionView:numberOfItemsInSection:", how_many_in as P),
            ("collectionView:itemForRepresentedObjectAtIndexPath:", the_item as P),
            ("collectionView:viewForSupplementaryElementOfKind:atIndexPath:", the_header as P),
            ("collectionView:didSelectItemsAtIndexPaths:", chose as P),
        ]);
        let s = send(send(class("NSScrollView"), "alloc", &[]), "init", &[]);
        set_view_frame(s, CGRect::new(0.0, 0.0, 320.0, 200.0));
        let v = send(send(class("NSCollectionView"), "alloc", &[]), "init", &[]);
        send(v, "registerClass:forItemWithIdentifier:", &[class("NSCollectionViewItem") as usize, text("cell") as usize]);
        send(v, "registerClass:forSupplementaryViewOfKind:withIdentifier:", &[class("NSView") as usize, text(HEADER) as usize, text("head") as usize]);
        send(v, "setCollectionViewLayout:", &[l as usize]);
        send(v, "setSelectable:", &[1]);
        send(v, "setAllowsMultipleSelection:", &[1]);
        let d = send(send(c, "alloc", &[]), "init", &[]);
        send(v, "setDelegate:", &[d as usize]);
        send(v, "setDataSource:", &[d as usize]);
        send(s, "setDocumentView:", &[v as usize]);
        send(v, "layout", &[]);
        v
    }
    fn names(v: Id) -> Vec<String> {
        list(send(v, "visibleItems", &[])).into_iter().map(|i| string(send(i, "title", &[])).unwrap_or_default()).collect()
    }
    fn at(v: Id, p: Path) -> [f64; 4] {
        let f = attributes_at(v, p).unwrap().frame;
        [f.origin.x, f.origin.y, f.size.width, f.size.height]
    }
    fn flow() -> Id {
        crate::init_appkit_classes();
        let l = new("NSCollectionViewFlowLayout");
        obuntu_abi_darwin::guest_call::call_c_fp(method(l, "setItemSize:"), &[l as u64, 0], &[90.0, 40.0]);
        l
    }

    #[test]
    fn a_flow_makes_only_what_is_seen() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let v = shown_with(flow(), &[100]);
        // Three to a line of 320: what is left over is shared.
        assert_eq!((at(v, (0, 0)), at(v, (0, 1)), at(v, (0, 3))), ([0.0, 0.0, 90.0, 40.0], [115.0, 0.0, 90.0, 40.0], [0.0, 50.0, 90.0, 40.0]));
        assert_eq!(view(v).unwrap().frame.size.height, 34.0 * 50.0 - 10.0);
        let made = names(v);
        assert!(made.len() < 25 && made[0] == "0.0", "{made:?}");
        send(v, "scrollToItemsAtIndexPaths:scrollPosition:", &[path_set([(0, 99)]) as usize, 4]);
        let made = names(v);
        assert!(made.len() < 25 && made.contains(&"0.99".to_owned()) && !made.contains(&"0.0".to_owned()), "{made:?}");
    }

    #[test]
    fn changes_keep_what_was_there() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let v = shown_with(flow(), &[5]);
        send(v, "setSelectionIndexPaths:", &[path_set([(0, 2)]) as usize]);
        let second = send(v, "itemAtIndexPath:", &[path_object((0, 2)) as usize]);
        assert!(yes(second, "isSelected"));
        *MODEL.lock().unwrap() = vec![6];
        send(v, "insertItemsAtIndexPaths:", &[path_set([(0, 0)]) as usize]);
        assert_eq!(paths(send(v, "selectionIndexPaths", &[])), [(0, 3)]);
        send(v, "layout", &[]);
        assert_eq!(send(v, "itemAtIndexPath:", &[path_object((0, 3)) as usize]), second, "it is the same item, further on");
        *MODEL.lock().unwrap() = vec![5];
        send(v, "deleteItemsAtIndexPaths:", &[path_set([(0, 3)]) as usize]);
        assert!(paths(send(v, "selectionIndexPaths", &[])).is_empty());
        send(v, "layout", &[]);
        assert_eq!(names(v).len(), 5);
        let is = changed(&[3, 2], &[Update::DeleteSection(0), Update::Insert((0, 1)), Update::Move((1, 0), (0, 2))]);
        assert_eq!(is, [vec![Some((1, 1)), None, Some((1, 0))]]);
    }

    #[test]
    fn keys_move_the_choice() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let v = shown_with(flow(), &[9]);
        TOLD.lock().unwrap().clear();
        for m in ["moveRight:", "moveRight:", "moveDown:"] {
            send(v, m, &[0]);
        }
        assert_eq!(*TOLD.lock().unwrap(), ["[(0, 0)]", "[(0, 1)]", "[(0, 4)]"]);
        send(v, "moveRightAndModifySelection:", &[0]);
        assert_eq!(paths(send(v, "selectionIndexPaths", &[])), [(0, 4), (0, 5)]);
    }

    fn dimension(m: &str, v: f64) -> Id {
        let c = class("NSCollectionLayoutDimension");
        obuntu_abi_darwin::guest_call::call_c_fp(method(c, m), &[c as u64, 0], &[v]) as Id
    }
    fn sized(w: Id, h: Id) -> Id {
        send(class("NSCollectionLayoutSize"), "sizeWithWidthDimension:heightDimension:", &[w as usize, h as usize])
    }
    #[test]
    fn a_compositional_layout_with_headers_that_stay() {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        crate::init_appkit_classes();
        let (of_w, of_h, points) = ("fractionalWidthDimension:", "fractionalHeightDimension:", "absoluteDimension:");
        let item = send(class("NSCollectionLayoutItem"), "itemWithLayoutSize:", &[sized(dimension(of_w, 0.25), dimension(of_h, 1.0)) as usize]);
        let group = send(class("NSCollectionLayoutGroup"), "horizontalGroupWithLayoutSize:subitems:", &[sized(dimension(of_w, 1.0), dimension(points, 60.0)) as usize, array(vec![item]) as usize]);
        let section = send(class("NSCollectionLayoutSection"), "sectionWithGroup:", &[group as usize]);
        let head = send(class("NSCollectionLayoutBoundarySupplementaryItem"), "boundarySupplementaryItemWithLayoutSize:elementKind:alignment:", &[sized(dimension(of_w, 1.0), dimension(points, 24.0)) as usize, text(HEADER) as usize, 1]);
        send(head, "setPinToVisibleBounds:", &[1]);
        send(section, "setBoundarySupplementaryItems:", &[array(vec![head]) as usize]);
        let l = objc_autorelease(send(send(class("NSCollectionViewCompositionalLayout"), "alloc", &[]), "initWithSection:", &[section as usize]));
        let v = shown_with(l, &[30, 6]);
        assert_eq!((at(v, (0, 1)), at(v, (0, 4)), at(v, (1, 0))), ([80.0, 24.0, 80.0, 60.0], [0.0, 84.0, 80.0, 60.0], [0.0, 24.0 + 8.0 * 60.0 + 24.0, 80.0, 60.0]));
        send(v, "scrollToItemsAtIndexPaths:scrollPosition:", &[path_set([(0, 12)]) as usize, 1]);
        let h = send(v, "supplementaryViewForElementKind:atIndexPath:", &[text(HEADER) as usize, path_object((0, 0)) as usize]);
        assert_eq!(view(h).unwrap().frame.origin.y, 204.0, "the header is on top of what is seen");
        *MODEL.lock().unwrap() = vec![28, 6];
        send(v, "deleteItemsAtIndexPaths:", &[path_set([(0, 12), (0, 13)]) as usize]);
        send(v, "layout", &[]);
    }
}
