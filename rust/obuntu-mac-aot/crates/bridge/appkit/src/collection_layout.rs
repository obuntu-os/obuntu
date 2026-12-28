//! How a collection view's items lie: `NSCollectionViewLayout` and the layouts AppKit has.
//! Each of ours works out a plan (`Place`s) when it is prepared, and answers from it, so that
//! an app's subclass can change what it is told by its superclass.

use obuntu_abi_darwin::guest_call::{call_c_for_four, call_c_for_pair, call_c_with_rect, GuestRect};
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGPoint, CGRect, CGSize};
use std::collections::{BTreeMap, HashMap};

pub(crate) type Path = (usize, usize);
/// The item of a path that has only a section.
pub(crate) const ALONE: usize = usize::MAX;
pub(crate) const HEADER: &str = "UICollectionElementKindSectionHeader";
pub(crate) const FOOTER: &str = "UICollectionElementKindSectionFooter";
/// Items, what goes with them, and what is only for looks.
pub(crate) const ITEM: usize = 0;
pub(crate) const SUPPLEMENTARY: usize = 1;
pub(crate) const DECORATION: usize = 2;

pub(crate) fn number(o: Id, m: &str) -> usize {
    send(o, m, &[]) as usize
}
pub(crate) fn yes(o: Id, m: &str) -> bool {
    asks(o, m, &[])
}
fn real(o: Id, key: &'static str, usual: f64) -> f64 {
    f64::from_bits(props::load_or(o, key, usual.to_bits()))
}
pub(crate) fn method(o: Id, m: &str) -> usize {
    class_getMethodImplementation(object_getClass(o), intern_sel(m)) as usize
}
pub(crate) fn guest(r: CGRect) -> GuestRect {
    GuestRect { x: r.origin.x, y: r.origin.y, w: r.size.width, h: r.size.height }
}
pub(crate) fn ask_with_rect(o: Id, m: &str, r: CGRect) -> Id {
    call_c_with_rect(method(o, m), &[o as u64, intern_sel(m) as u64], guest(r)) as Id
}
pub(crate) fn new(name: &str) -> Id {
    objc_autorelease(send(send(class(name), "alloc", &[]), "init", &[]))
}
pub(crate) fn path_object((section, item): Path) -> Id {
    if item == ALONE { send(class("NSIndexPath"), "indexPathWithIndex:", &[section]) } else { send(class("NSIndexPath"), "indexPathForItem:inSection:", &[item, section]) }
}
pub(crate) fn path_of(o: Id) -> Path {
    let at = |i: usize| send(o, "indexAtPosition:", &[i]) as usize;
    if o.is_null() { (0, ALONE) } else { (at(0), if number(o, "length") < 2 { ALONE } else { at(1) }) }
}
fn meet(a: &CGRect, b: &CGRect) -> bool {
    a.origin.x < b.origin.x + b.size.width && b.origin.x < a.origin.x + a.size.width && a.origin.y < b.origin.y + b.size.height && b.origin.y < a.origin.y + a.size.height
}

/// Four lengths, as `NSEdgeInsets` (top, left, bottom, right) and `NSDirectionalEdgeInsets`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Quad([f64; 4]);
/// The values of an object that are made of several numbers.
const SETS: [&str; 6] = ["sectionInset", "itemSize", "headerReferenceSize", "footerReferenceSize", "contentInsets", "margins"];
const MORE: [&str; 4] = ["estimatedItemSize", "minimumItemSize", "maximumItemSize", "offset"];
fn key(k: usize) -> &'static str {
    if k < SETS.len() { SETS[k] } else { MORE[k - SETS.len()] }
}
fn quad(o: Id, key: &'static str) -> [f64; 4] {
    if props::load(o, key) == 0 { [0.0; 4] } else { with::<Quad, _>(props::load(o, key) as Id, |q| q.0) }
}
fn set_quad(o: Id, key: &'static str, v: [f64; 4]) {
    with::<Quad, _>(props::companion::<Quad>(o, key), |q| q.0 = v);
}
extern "C-unwind" fn get_quad<const K: usize>(o: Id, _: Sel) -> Quad {
    Quad(quad(o, key(K)))
}
extern "C-unwind" fn put_quad<const K: usize>(o: Id, _: Sel, v: Quad) {
    set_quad(o, key(K), v.0);
    changed(o);
}
extern "C-unwind" fn get_size<const K: usize>(o: Id, _: Sel) -> CGSize {
    size(o, key(K))
}
extern "C-unwind" fn put_size<const K: usize>(o: Id, _: Sel, v: CGSize) {
    set_quad(o, key(K), [v.width, v.height, 0.0, 0.0]);
    changed(o);
}
fn size(o: Id, key: &'static str) -> CGSize {
    let [width, height, ..] = quad(o, key);
    // `itemSize` begins as a square.
    if key == "itemSize" && props::load(o, key) == 0 { CGSize { width: 50.0, height: 50.0 } } else { CGSize { width, height } }
}
/// A layout one of whose values changed has to be worked out again.
fn changed(o: Id) {
    if is_a(o, "NSCollectionViewLayout") {
        send(o, "invalidateLayout", &[]);
    }
}
/// A number of a layout, with its setter telling the layout.
extern "C-unwind" fn put_real<const K: usize>(o: Id, _: Sel, v: f64) {
    props::store(o, REALS[K], Kind::Real, v.to_bits());
    changed(o);
}
const REALS: [&str; 3] = ["minimumLineSpacing", "minimumInteritemSpacing", "interSectionSpacing"];
extern "C-unwind" fn put_whole<const K: usize>(o: Id, _: Sel, v: usize) {
    props::store(o, WHOLES[K], Kind::Int, v as u64);
    changed(o);
}
const WHOLES: [&str; 5] = ["scrollDirection", "sectionHeadersPinToVisibleBounds", "sectionFootersPinToVisibleBounds", "maximumNumberOfRows", "maximumNumberOfColumns"];

// ---------------------------------------------------------------- Attributes

#[derive(Clone, Default)]
struct Attributes {
    frame: CGRect,
    alpha: Option<f64>,
    z: isize,
    hidden: bool,
    path: Held,
    kind: Held,
    category: usize,
}
fn attributes<R>(o: Id, f: impl FnOnce(&mut Attributes) -> R) -> R {
    with::<Attributes, R>(props::companion::<Attributes>(o, "attributes"), f)
}
pub(crate) struct Shown {
    pub frame: CGRect,
    pub alpha: f64,
    pub z: isize,
    pub hidden: bool,
    pub path: Path,
    pub kind: Option<String>,
    pub category: usize,
}
/// What attributes say, as an app's subclass may have changed it.
pub(crate) fn shown(o: Id) -> Shown {
    let (path, kind, category) = attributes(o, |a| (a.path.get(), a.kind.get(), a.category));
    let [x, y, w, h] = call_c_for_four(method(o, "frame"), &[o as u64, intern_sel("frame") as u64]);
    Shown { frame: CGRect::new(x, y, w, h), alpha: asks_real(o, "alpha"), z: number(o, "zIndex") as isize, hidden: yes(o, "isHidden"), path: path_of(path), kind: string(kind), category }
}
pub(crate) fn set_frame_of(o: Id, r: CGRect) {
    attributes(o, |a| a.frame = r);
}
fn new_attributes(of: Id, category: usize, kind: Id, path: Id) -> Id {
    let a = objc_autorelease(send(send(of, "alloc", &[]), "init", &[]));
    attributes(a, |s| (s.category, s.kind, s.path) = (category, Held::new(kind), Held::new(path)));
    a
}
extern "C-unwind" fn at_item(c: Id, _: Sel, path: Id) -> Id {
    new_attributes(c, ITEM, NIL, path)
}
extern "C-unwind" fn at_extra(c: Id, _: Sel, kind: Id, path: Id) -> Id {
    new_attributes(c, SUPPLEMENTARY, kind, path)
}
extern "C-unwind" fn at_decoration(c: Id, _: Sel, kind: Id, path: Id) -> Id {
    new_attributes(c, DECORATION, kind, path)
}
extern "C-unwind" fn at_gap(c: Id, _: Sel, path: Id) -> Id {
    const GAP: usize = 3;
    new_attributes(c, GAP, NIL, path)
}
extern "C-unwind" fn at_frame(o: Id, _: Sel) -> CGRect {
    attributes(o, |a| a.frame)
}
extern "C-unwind" fn at_set_frame(o: Id, _: Sel, r: CGRect) {
    attributes(o, |a| a.frame = r);
}
extern "C-unwind" fn at_size(o: Id, _: Sel) -> CGSize {
    attributes(o, |a| a.frame.size)
}
/// The size changes about the middle.
extern "C-unwind" fn at_set_size(o: Id, _: Sel, s: CGSize) {
    attributes(o, |a| {
        let f = a.frame;
        a.frame = CGRect::new(f.origin.x + (f.size.width - s.width) * 0.5, f.origin.y + (f.size.height - s.height) * 0.5, s.width, s.height);
    });
}
extern "C-unwind" fn at_alpha(o: Id, _: Sel) -> f64 {
    attributes(o, |a| a.alpha.unwrap_or(1.0))
}
extern "C-unwind" fn at_set_alpha(o: Id, _: Sel, v: f64) {
    attributes(o, |a| a.alpha = Some(v));
}
extern "C-unwind" fn at_z(o: Id, _: Sel) -> isize {
    attributes(o, |a| a.z)
}
extern "C-unwind" fn at_set_z(o: Id, _: Sel, z: isize) {
    attributes(o, |a| a.z = z);
}
extern "C-unwind" fn at_hidden(o: Id, _: Sel) -> bool {
    attributes(o, |a| a.hidden)
}
extern "C-unwind" fn at_set_hidden(o: Id, _: Sel, on: bool) {
    attributes(o, |a| a.hidden = on);
}
extern "C-unwind" fn at_path(o: Id, _: Sel) -> Id {
    attributes(o, |a| a.path.get())
}
extern "C-unwind" fn at_set_path(o: Id, _: Sel, p: Id) {
    attributes(o, |a| a.path = Held::new(p));
}
extern "C-unwind" fn at_kind(o: Id, _: Sel) -> Id {
    attributes(o, |a| a.kind.get())
}
extern "C-unwind" fn at_category(o: Id, _: Sel) -> usize {
    attributes(o, |a| a.category)
}
extern "C-unwind" fn at_copy(o: Id, _: Sel, _: usize) -> Id {
    let c = send(send(object_getClass(o) as Id, "alloc", &[]), "init", &[]);
    let s = attributes(o, |a| a.clone());
    attributes(c, |a| *a = s);
    c
}

// ---------------------------------------------------------------- The plan

/// Where one element is.
#[derive(Clone, Debug)]
pub(crate) struct Place {
    kind: Option<String>,
    category: usize,
    path: Path,
    frame: CGRect,
    z: isize,
    /// It stays in sight as long as its section is: where the section begins and ends, and
    /// whether it keeps to the end.
    pin: Option<(f64, f64, bool)>,
    /// It moves along with the section that scrolls the other way.
    rides: bool,
}
/// A section that scrolls across the way the others do.
#[derive(Clone, Default, Debug)]
pub(crate) struct Lane {
    pub room: CGRect,
    pub long: f64,
    pub stops: Vec<f64>,
    pub how: usize,
    pub offset: f64,
    gathered: f64,
}
type Key = (Option<String>, Path);
#[derive(Default)]
struct Plan {
    valid: bool,
    places: Vec<Place>,
    size: CGSize,
    room: CGSize,
    /// The sizes of what tells its own.
    measured: HashMap<Key, CGSize>,
    guessed: std::collections::HashSet<Key>,
    lanes: BTreeMap<usize, Lane>,
}
fn plan<R>(l: Id, f: impl FnOnce(&mut Plan) -> R) -> R {
    with::<Plan, R>(props::companion::<Plan>(l, "plan"), f)
}
fn horizontal(l: Id) -> bool {
    number(l, "scrollDirection") == 1
}
pub(crate) fn is_valid(l: Id) -> bool {
    plan(l, |p| p.valid)
}
pub(crate) fn prepare(l: Id) {
    let room = room(l);
    plan(l, |p| (p.valid, p.room) = (true, room));
    send(l, "prepareLayout", &[]);
}
/// Whether a plan is for another room than there is now.
pub(crate) fn outgrown(l: Id, seen: CGRect) -> bool {
    let (now, then) = (room(l), plan(l, |p| p.room));
    if (now.width - then.width).abs() < 0.5 && (now.height - then.height).abs() < 0.5 {
        return false;
    }
    if method(l, "shouldInvalidateLayoutForBoundsChange:") != la_should as *const () as usize {
        return ask_with_rect(l, "shouldInvalidateLayoutForBoundsChange:", seen) as usize & 0xff != 0;
    }
    true
}
/// Whether an element's size was only a guess, which what is shown there can better.
pub(crate) fn is_guessed(l: Id, kind: &Option<String>, path: Path) -> bool {
    plan(l, |p| p.guessed.contains(&(kind.clone(), path)))
}
pub(crate) fn measured(l: Id, kind: &Option<String>, path: Path, s: CGSize) -> bool {
    let key = (kind.clone(), path);
    let new = plan(l, |p| p.measured.get(&key).is_none_or(|m| (m.width - s.width).abs() > 0.5 || (m.height - s.height).abs() > 0.5));
    if new {
        plan(l, |p| p.measured.insert(key, s));
    }
    new
}
pub(crate) fn forget_sizes(l: Id) {
    plan(l, |p| p.measured.clear());
}
/// The section scrolling across that is under a place.
pub(crate) fn lane_at(l: Id, at: CGPoint) -> Option<usize> {
    plan(l, |p| p.lanes.iter().find(|(_, l)| meet(&l.room, &CGRect::new(at.x, at.y, 0.1, 0.1))).map(|(&s, _)| s))
}
/// Moves such a section; false when it is as far as it goes.
pub(crate) fn ride(l: Id, section: usize, by: f64) -> bool {
    let across = !horizontal(l);
    plan(l, |p| {
        let Some(lane) = p.lanes.get_mut(&section) else { return false };
        let seen = if across { lane.room.size.width } else { lane.room.size.height };
        let far = (lane.long - seen).max(0.0);
        const FREE: usize = 1;
        let to = if lane.how == FREE {
            lane.offset + by
        } else {
            // One that goes from group to group does so once pushed enough.
            const PUSH: f64 = 30.0;
            lane.gathered += by;
            if lane.gathered.abs() < PUSH {
                return true;
            }
            lane.gathered = 0.0;
            if by > 0.0 { lane.stops.iter().copied().find(|&s| s > lane.offset + 1.0).unwrap_or(far) } else { lane.stops.iter().copied().rev().find(|&s| s < lane.offset - 1.0).unwrap_or(0.0) }
        };
        let to = to.clamp(0.0, far);
        let moved = (to - lane.offset).abs() > 0.01;
        lane.offset = to;
        moved
    })
}
/// An element's frame as it is now: kept in sight, or moved along.
fn now(l: Id, p: &Place, seen: CGRect, lanes: &BTreeMap<usize, Lane>) -> CGRect {
    let mut f = p.frame;
    let across = horizontal(l);
    if let Some((from, to, end)) = p.pin {
        let (at, long, top, room) = if across { (f.origin.x, f.size.width, seen.origin.x, seen.size.width) } else { (f.origin.y, f.size.height, seen.origin.y, seen.size.height) };
        let new = if end { at.min(top + room - long).max(from) } else { at.max(top).min(to - long).max(at) };
        if across { f.origin.x = new } else { f.origin.y = new }
    }
    if p.rides {
        let by = lanes.get(&p.path.0).map_or(0.0, |l| l.offset);
        if across { f.origin.y -= by } else { f.origin.x -= by }
    }
    f
}
fn attributes_class(l: Id) -> Id {
    send(object_getClass(l) as Id, "layoutAttributesClass", &[])
}
fn seen_of(l: Id) -> CGRect {
    let v = collection(l);
    if v.is_null() { CGRect::default() } else { crate::scrolling::visible(v) }
}
fn as_attributes(l: Id, p: &Place, frame: CGRect) -> Id {
    let kind = p.kind.as_deref().map_or(NIL, text);
    let a = new_attributes(attributes_class(l), p.category, kind, path_object(p.path));
    attributes(a, |a| (a.frame, a.z) = (frame, p.z));
    a
}

// ---------------------------------------------------------------- NSCollectionViewLayout

pub(crate) fn collection(l: Id) -> Id {
    props::load(l, "collectionView") as Id
}
/// The room there is for the items: what the collection view is seen through.
fn room(l: Id) -> CGSize {
    let v = collection(l);
    if v.is_null() {
        return CGSize::default();
    }
    crate::collection::room(v)
}
fn counts(l: Id) -> Vec<usize> {
    crate::collection::counts(collection(l))
}
extern "C-unwind" fn la_nothing(_: Id, _: Sel) {}
extern "C-unwind" fn la_invalidate(l: Id, _: Sel) {
    let c = objc_autorelease(send(send(send(object_getClass(l) as Id, "invalidationContextClass", &[]), "alloc", &[]), "init", &[]));
    send(l, "invalidateLayoutWithContext:", &[c as usize]);
}
extern "C-unwind" fn la_invalidate_with(l: Id, _: Sel, _: Id) {
    plan(l, |p| p.valid = false);
    crate::collection::needs_layout(collection(l));
}
extern "C-unwind" fn la_content(l: Id, _: Sel) -> CGSize {
    plan(l, |p| p.size)
}
extern "C-unwind" fn la_in(l: Id, _: Sel, r: CGRect) -> Id {
    let seen = seen_of(l);
    let (places, lanes) = plan(l, |p| (p.places.clone(), p.lanes.clone()));
    array(places.iter().map(|p| (p, now(l, p, seen, &lanes))).filter(|(_, f)| meet(f, &r)).map(|(p, f)| as_attributes(l, p, f)).collect())
}
fn find(l: Id, category: usize, kind: Id, path: Id) -> Id {
    let (kind, path) = (string(kind), path_of(path));
    let (found, lanes) = plan(l, |p| (p.places.iter().find(|p| p.category == category && p.path == path && p.kind == kind).cloned(), p.lanes.clone()));
    found.map_or(NIL, |p| as_attributes(l, &p, now(l, &p, seen_of(l), &lanes)))
}
extern "C-unwind" fn la_item(l: Id, _: Sel, path: Id) -> Id {
    find(l, ITEM, NIL, path)
}
extern "C-unwind" fn la_extra(l: Id, _: Sel, kind: Id, path: Id) -> Id {
    find(l, SUPPLEMENTARY, kind, path)
}
extern "C-unwind" fn la_decoration(l: Id, _: Sel, kind: Id, path: Id) -> Id {
    find(l, DECORATION, kind, path)
}
/// The space before an item: thin, and as tall as it.
extern "C-unwind" fn la_gap(l: Id, _: Sel, path: Id) -> Id {
    let (s, i) = path_of(path);
    let of = |i: usize| send(l, "layoutAttributesForItemAtIndexPath:", &[path_object((s, i)) as usize]);
    let (before, a) = if i > 0 { (of(i - 1), of(i)) } else { (NIL, of(i)) };
    if a.is_null() && before.is_null() {
        return NIL;
    }
    let near = |a: Id| shown(a).frame;
    let f = match (before.is_null(), a.is_null()) {
        (false, false) if (near(before).origin.y - near(a).origin.y).abs() < 1.0 => {
            let (b, a) = (near(before), near(a));
            CGRect::new(b.origin.x + b.size.width, a.origin.y, a.origin.x - b.origin.x - b.size.width, a.size.height)
        }
        (_, false) => CGRect::new(near(a).origin.x - 4.0, near(a).origin.y, 4.0, near(a).size.height),
        _ => CGRect::new(near(before).origin.x + near(before).size.width, near(before).origin.y, 4.0, near(before).size.height),
    };
    let g = send(attributes_class(l), "layoutAttributesForInterItemGapBeforeIndexPath:", &[path as usize]);
    attributes(g, |a| a.frame = f);
    g
}
/// What something let go of at a place goes on or before.
extern "C-unwind" fn la_drop(l: Id, s: Sel, at: CGPoint) -> Id {
    let around = CGRect::new(at.x - 200.0, at.y - 200.0, 400.0, 400.0);
    let all: Vec<Shown> = list(ask_with_rect(l, "layoutAttributesForElementsInRect:", around)).into_iter().map(shown).filter(|a| a.category == ITEM).collect();
    if let Some(a) = all.iter().find(|a| meet(&a.frame, &CGRect::new(at.x, at.y, 0.1, 0.1))) {
        return send(l, "layoutAttributesForItemAtIndexPath:", &[path_object(a.path) as usize]);
    }
    let next = all.iter().filter(|a| a.frame.origin.y + a.frame.size.height > at.y).min_by(|a, b| {
        let far = |a: &Shown| (a.frame.origin.y - at.y).max(0.0) * 1000.0 + if a.frame.origin.x >= at.x { a.frame.origin.x - at.x } else { 1e5 };
        far(a).total_cmp(&far(b))
    });
    let path = next.map(|a| a.path).or_else(|| counts(l).iter().enumerate().rev().find(|(_, &n)| n > 0).map(|(s, &n)| (s, n))).unwrap_or((0, 0));
    la_gap(l, s, path_object(path))
}
extern "C-unwind" fn la_should(l: Id, _: Sel, r: CGRect) -> bool {
    let then = plan(l, |p| p.room);
    if horizontal(l) { (then.height - r.size.height).abs() > 0.5 } else { (then.width - r.size.width).abs() > 0.5 }
}
extern "C-unwind" fn la_context(l: Id, _: Sel, _: CGRect) -> Id {
    objc_autorelease(send(send(send(object_getClass(l) as Id, "invalidationContextClass", &[]), "alloc", &[]), "init", &[]))
}
extern "C-unwind" fn la_no(_: Id, _: Sel, _: Id, _: Id) -> bool {
    false
}
extern "C-unwind" fn la_preferred_context(l: Id, s: Sel, _: Id, _: Id) -> Id {
    la_context(l, s, CGRect::default())
}
extern "C-unwind" fn la_offset(_: Id, _: Sel, at: CGPoint) -> CGPoint {
    at
}
extern "C-unwind" fn la_offset_fast(_: Id, _: Sel, at: CGPoint, _: CGPoint) -> CGPoint {
    at
}
/// What comes and goes does so where it is.
extern "C-unwind" fn la_come_item(l: Id, _: Sel, path: Id) -> Id {
    let a = send(l, "layoutAttributesForItemAtIndexPath:", &[path as usize]);
    if !a.is_null() {
        attributes(a, |a| a.alpha = Some(0.0));
    }
    a
}
extern "C-unwind" fn la_come_extra(l: Id, _: Sel, kind: Id, path: Id) -> Id {
    let a = send(l, "layoutAttributesForSupplementaryViewOfKind:atIndexPath:", &[kind as usize, path as usize]);
    if !a.is_null() {
        attributes(a, |a| a.alpha = Some(0.0));
    }
    a
}
extern "C-unwind" fn la_attributes_class(_: Id, _: Sel) -> Id {
    class("NSCollectionViewLayoutAttributes")
}
extern "C-unwind" fn la_context_class(_: Id, _: Sel) -> Id {
    class("NSCollectionViewLayoutInvalidationContext")
}
extern "C-unwind" fn fl_context_class(_: Id, _: Sel) -> Id {
    class("NSCollectionViewFlowLayoutInvalidationContext")
}
extern "C-unwind" fn la_register(l: Id, s: Sel, c: Id, kind: Id) {
    let maker = props::load(l, "decorations") as Id;
    let maker = if maker.is_null() {
        let d = send(class("NSMutableDictionary"), "dictionary", &[]);
        props::store(l, "decorations", Kind::Strong, d as u64);
        d
    } else {
        maker
    };
    let _ = s;
    if c.is_null() {
        send(maker, "removeObjectForKey:", &[kind as usize]);
    } else {
        send(maker, "setObject:forKey:", &[c as usize, kind as usize]);
    }
}
/// The class or interface file for decorations of a kind.
pub(crate) fn decoration_maker(l: Id, kind: &str) -> Id {
    let d = props::load(l, "decorations") as Id;
    if d.is_null() { NIL } else { send(d, "objectForKey:", &[text(kind) as usize]) }
}

// ---------------------------------------------------------------- Lengths along and across

/// Turns a place along the way the items go on, and across it, into one in the view.
#[derive(Clone, Copy)]
struct Way(bool);
impl Way {
    fn rect(self, along: f64, across: f64, long: f64, wide: f64) -> CGRect {
        if self.0 { CGRect::new(along, across, long, wide) } else { CGRect::new(across, along, wide, long) }
    }
    /// How long along, and how wide across.
    fn parts(self, s: CGSize) -> (f64, f64) {
        if self.0 { (s.width, s.height) } else { (s.height, s.width) }
    }
    fn size(self, long: f64, wide: f64) -> CGSize {
        if self.0 { CGSize { width: long, height: wide } } else { CGSize { width: wide, height: long } }
    }
    /// The room at the beginning, the end, and the two sides.
    fn sides(self, [top, left, bottom, right]: [f64; 4]) -> [f64; 4] {
        if self.0 { [left, right, top, bottom] } else { [top, bottom, left, right] }
    }
}
fn item(path: Path, frame: CGRect) -> Place {
    Place { kind: None, category: ITEM, path, frame, z: 0, pin: None, rides: false }
}

// ---------------------------------------------------------------- NSCollectionViewFlowLayout

fn delegate_size(l: Id, m: &str, last: usize) -> Option<CGSize> {
    let v = collection(l);
    let d = send(v, "delegate", &[]);
    responds(d, m).then(|| {
        let (width, height) = call_c_for_pair(method(d, m), &[d as u64, intern_sel(m) as u64, v as u64, l as u64, last as u64], &[]);
        CGSize { width, height }
    })
}
fn delegate_length(l: Id, m: &str, section: usize) -> Option<f64> {
    delegate_size(l, m, section).map(|s| s.width)
}
fn delegate_insets(l: Id, section: usize) -> Option<[f64; 4]> {
    let v = collection(l);
    let d = send(v, "delegate", &[]);
    let m = "collectionView:layout:insetForSectionAtIndex:";
    responds(d, m).then(|| call_c_for_four(method(d, m), &[d as u64, intern_sel(m) as u64, v as u64, l as u64, section as u64]))
}
extern "C-unwind" fn fl_prepare(l: Id, _: Sel) {
    let way = Way(horizontal(l));
    let (_, wide) = way.parts(room(l));
    let guess = size(l, "estimatedItemSize");
    let guesses = guess.width > 0.0 && guess.height > 0.0;
    let known = plan(l, |p| p.measured.clone());
    let mut places = Vec::new();
    let mut guessed = std::collections::HashSet::new();
    let mut at = 0.0;
    let folded = props::load(l, "folded") as Id;
    for (s, n) in counts(l).into_iter().enumerate() {
        let start = at;
        let [before, after, left, right] = way.sides(delegate_insets(l, s).unwrap_or_else(|| quad(l, "sectionInset")));
        let line_gap = delegate_length(l, "collectionView:layout:minimumLineSpacingForSectionAtIndex:", s).unwrap_or_else(|| real(l, "minimumLineSpacing", 10.0));
        let gap = delegate_length(l, "collectionView:layout:minimumInteritemSpacingForSectionAtIndex:", s).unwrap_or_else(|| real(l, "minimumInteritemSpacing", 10.0));
        let (head, _) = way.parts(delegate_size(l, "collectionView:layout:referenceSizeForHeaderInSection:", s).unwrap_or_else(|| size(l, "headerReferenceSize")));
        let (foot, _) = way.parts(delegate_size(l, "collectionView:layout:referenceSizeForFooterInSection:", s).unwrap_or_else(|| size(l, "footerReferenceSize")));
        let header = (head > 0.0).then(|| {
            places.push(Place { kind: Some(HEADER.into()), category: SUPPLEMENTARY, path: (s, 0), frame: way.rect(at, 0.0, head, wide), z: 0, pin: None, rides: false });
            places.len() - 1
        });
        at += head + before;
        let inner = (wide - left - right).max(0.0);
        let sizes: Vec<(f64, f64)> = (0..n)
            .map(|i| {
                let own = if guesses { None } else { delegate_size(l, "collectionView:layout:sizeForItemAtIndexPath:", path_object((s, i)) as usize) };
                if guesses {
                    guessed.insert((None, (s, i)));
                }
                way.parts(own.or_else(|| known.get(&(None, (s, i))).copied().filter(|_| guesses)).unwrap_or(if guesses { guess } else { size(l, "itemSize") }))
            })
            .collect();
        let alike = sizes.windows(2).all(|w| w[0] == w[1]);
        let is_folded = !folded.is_null() && asks(folded, "containsIndex:", &[s]);
        let mut i = 0;
        while i < n {
            let mut used = sizes[i].1;
            let mut end = i + 1;
            while end < n && used + gap + sizes[end].1 <= inner + 0.01 {
                used += gap + sizes[end].1;
                end += 1;
            }
            let count = end - i;
            let long = sizes[i..end].iter().map(|s| s.0).fold(0.0, f64::max);
            // Full lines go from side to side; the last keeps to the columns of the others.
            let bare: f64 = sizes[i..end].iter().map(|s| s.1).sum();
            let fits = if alike { (((inner + gap) / (sizes[i].1 + gap)).floor() as usize).max(1) } else { count };
            let between = match () {
                () if alike && fits > 1 => ((inner - fits as f64 * sizes[i].1) / (fits - 1) as f64).max(gap),
                () if !alike && count > 1 && end < n => (inner - bare) / (count - 1) as f64,
                () => gap,
            };
            let mut x = left + if fits == 1 && count == 1 { ((inner - bare) * 0.5).max(0.0) } else { 0.0 };
            for (j, &(tall, across)) in sizes.iter().enumerate().take(end).skip(i) {
                places.push(item((s, j), way.rect(at + (long - tall) * 0.5, x, tall, across)));
                x += across + between;
            }
            at += long;
            i = end;
            // A section folded up is one line, which scrolls across.
            if is_folded {
                let first = places.len() - count;
                places.truncate(first);
                let mut x = left;
                for (j, &(tall, across)) in sizes.iter().enumerate() {
                    places.push(Place { rides: true, ..item((s, j), way.rect(at - long + (long - tall) * 0.5, x, tall, across)) });
                    x += across + gap;
                }
                let lane = Lane { room: way.rect(at - long, 0.0, long, wide), long: x - gap + right, how: 1, ..Lane::default() };
                keep_lane(l, s, lane);
                break;
            }
            if i < n {
                at += line_gap;
            }
        }
        if !is_folded {
            plan(l, |p| p.lanes.remove(&s));
        }
        at += after;
        if foot > 0.0 {
            let pin = yes(l, "sectionFootersPinToVisibleBounds").then_some((start + head, at + foot, true));
            places.push(Place { kind: Some(FOOTER.into()), category: SUPPLEMENTARY, path: (s, 0), frame: way.rect(at, 0.0, foot, wide), z: if pin.is_some() { 1024 } else { 0 }, pin, rides: false });
            at += foot;
        }
        if let Some(h) = header.filter(|_| yes(l, "sectionHeadersPinToVisibleBounds")) {
            (places[h].pin, places[h].z) = (Some((start, at - foot, false)), 1024);
        }
    }
    let total = way.size(at, wide);
    plan(l, |p| (p.places, p.size, p.guessed) = (places, total, guessed));
}
/// Puts a section that scrolls across where it is now, as far along as it was.
fn keep_lane(l: Id, s: usize, mut lane: Lane) {
    let wide = if horizontal(l) { lane.room.size.height } else { lane.room.size.width };
    plan(l, |p| {
        lane.offset = p.lanes.get(&s).map_or(0.0, |o| o.offset).clamp(0.0, (lane.long - wide).max(0.0));
        p.lanes.insert(s, lane);
    });
}
extern "C-unwind" fn fl_folded(l: Id, _: Sel, s: usize) -> bool {
    let f = props::load(l, "folded") as Id;
    !f.is_null() && asks(f, "containsIndex:", &[s])
}
extern "C-unwind" fn fl_fold(l: Id, _: Sel, s: usize) {
    let f = props::load(l, "folded") as Id;
    let f = if f.is_null() {
        let f = send(class("NSMutableIndexSet"), "indexSet", &[]);
        props::store(l, "folded", Kind::Strong, f as u64);
        f
    } else {
        f
    };
    send(f, "addIndex:", &[s]);
    changed(l);
}
extern "C-unwind" fn fl_unfold(l: Id, _: Sel, s: usize) {
    let f = props::load(l, "folded") as Id;
    if !f.is_null() {
        send(f, "removeIndex:", &[s]);
    }
    changed(l);
}

// ---------------------------------------------------------------- NSCollectionViewGridLayout

extern "C-unwind" fn gr_prepare(l: Id, _: Sel) {
    let room = room(l);
    let [top, left, bottom, right] = quad(l, "margins");
    let (gap, line_gap) = (real(l, "minimumInteritemSpacing", 0.0), real(l, "minimumLineSpacing", 0.0));
    let (least, most) = (size(l, "minimumItemSize"), size(l, "maximumItemSize"));
    let inner = (room.width - left - right).max(0.0);
    let n: usize = counts(l).iter().sum();
    let (rows, columns) = (number(l, "maximumNumberOfRows"), number(l, "maximumNumberOfColumns"));
    let mut across = if least.width > 0.0 { (((inner + gap) / (least.width + gap)).floor() as usize).max(1) } else { columns.max(1) };
    if columns > 0 {
        across = across.min(columns);
    }
    let mut w = ((inner - gap * (across - 1) as f64) / across as f64).max(least.width);
    if most.width > 0.0 {
        w = w.min(most.width);
    }
    let down = n.div_ceil(across.max(1));
    let mut h = least.height;
    if h <= 0.0 {
        let tall = (room.height - top - bottom).max(0.0);
        let of = if rows > 0 { rows } else { down.max(1) };
        h = ((tall - line_gap * (of - 1) as f64) / of as f64).max(1.0);
    } else if least.width > 0.0 && most.height > least.height {
        h = (least.height * w / least.width).min(most.height);
    }
    if most.height > 0.0 {
        h = h.min(most.height);
    }
    let limit = if rows > 0 { rows * across } else { usize::MAX };
    let mut places = Vec::new();
    let paths = counts(l).into_iter().enumerate().flat_map(|(s, n)| (0..n).map(move |i| (s, i)));
    for (k, path) in paths.enumerate().take(limit) {
        places.push(item(path, CGRect::new(left + (k % across) as f64 * (w + gap), top + (k / across) as f64 * (h + line_gap), w, h)));
    }
    let lines = n.min(limit).div_ceil(across.max(1));
    let tall = top + bottom + lines as f64 * h + lines.saturating_sub(1) as f64 * line_gap;
    plan(l, |p| (p.places, p.size) = (places, CGSize { width: room.width.max(least.width + left + right), height: tall }));
}

// ---------------------------------------------------------------- NSCollectionViewCompositionalLayout

enum Unit {
    OfWidth = 1,
    OfHeight = 2,
    Points = 3,
    Guess = 4,
}
extern "C-unwind" fn di_new<const U: usize>(_: Id, _: Sel, v: f64) -> Id {
    let d = new("NSCollectionLayoutDimension");
    props::store(d, "unit", Kind::Int, U as u64);
    props::store(d, "dimension", Kind::Real, v.to_bits());
    d
}
extern "C-unwind" fn di_is<const U: usize>(d: Id, _: Sel) -> bool {
    props::load(d, "unit") == U as u64
}
fn length(d: Id, room: CGSize) -> (f64, bool) {
    let v = real(d, "dimension", 0.0);
    match props::load(d, "unit") as usize {
        u if u == Unit::OfWidth as usize => (v * room.width, false),
        u if u == Unit::OfHeight as usize => (v * room.height, false),
        u => (v, u == Unit::Guess as usize),
    }
}
/// A size in a room, and which of its sides are guesses.
fn extent(o: Id, room: CGSize) -> (CGSize, bool, bool) {
    let s = send(o, "layoutSize", &[]);
    let ((width, a), (height, b)) = (length(send(s, "widthDimension", &[]), room), length(send(s, "heightDimension", &[]), room));
    (CGSize { width, height }, a, b)
}
fn spacing_of(o: Id) -> (f64, bool) {
    if o.is_null() { (0.0, false) } else { (real(o, "spacing", 0.0), props::load(o, "flexible") != 0) }
}
/// Space around an item, before and after it along the way of its group: how much, and whether it gives.
fn around(i: Id, along_x: bool) -> [(f64, bool); 2] {
    let e = send(i, "edgeSpacing", &[]);
    if e.is_null() {
        return [(0.0, false); 2];
    }
    (if along_x { ["leading", "trailing"] } else { ["top", "bottom"] }).map(|k| spacing_of(send(e, k, &[])))
}
fn inset(r: CGRect, [top, left, bottom, right]: [f64; 4]) -> CGRect {
    CGRect::new(r.origin.x + left, r.origin.y + top, (r.size.width - left - right).max(0.0), (r.size.height - top - bottom).max(0.0))
}
/// What lays out a section: its items one after another, and what they came to.
struct Filler<'a> {
    section: usize,
    next: usize,
    count: usize,
    known: &'a HashMap<Key, CGSize>,
    guessed: std::collections::HashSet<Key>,
    places: Vec<Place>,
}
impl Filler<'_> {
    fn left(&self) -> bool {
        self.next < self.count
    }
    /// Extras hung on an item's corner, as badges are.
    fn extras(&mut self, i: Id, path: Path, r: CGRect) {
        for x in list(send(i, "supplementaryItems", &[])) {
            let (s, ..) = extent(x, r.size);
            let kind = string(send(x, "elementKind", &[]));
            let frame = hung(r, s, send(x, "containerAnchor", &[]), send(x, "itemAnchor", &[]));
            self.places.push(Place { kind, category: SUPPLEMENTARY, path, frame, z: number(x, "zIndex") as isize, pin: None, rides: false });
        }
    }
    /// Lays an item, or a whole group, at a place; the answer is the size it takes.
    fn lay(&mut self, i: Id, at: CGPoint, room: CGSize, forced: Option<CGSize>) -> CGSize {
        let (mut s, guess_w, guess_h) = extent(i, room);
        if let Some(f) = forced {
            s = CGSize { width: if f.width > 0.0 { f.width } else { s.width }, height: if f.height > 0.0 { f.height } else { s.height } };
        }
        let insets = quad(i, "contentInsets");
        if is_a(i, "NSCollectionLayoutGroup") {
            return self.group(i, at, s, guess_w, guess_h, insets);
        }
        let path = (self.section, self.next);
        self.next += 1;
        if guess_w || guess_h {
            self.guessed.insert((None, path));
            if let Some(k) = self.known.get(&(None, path)) {
                s = CGSize { width: if guess_w { k.width } else { s.width }, height: if guess_h { k.height } else { s.height } };
            }
        }
        // The room around does not apply to a side that says its own size.
        let [t, l, b, r] = insets;
        let insets = [if guess_h { 0.0 } else { t }, if guess_w { 0.0 } else { l }, if guess_h { 0.0 } else { b }, if guess_w { 0.0 } else { r }];
        let frame = inset(CGRect::new(at.x, at.y, s.width, s.height), insets);
        self.places.push(item(path, frame));
        self.extras(i, path, frame);
        s
    }
    fn group(&mut self, g: Id, at: CGPoint, s: CGSize, guess_w: bool, guess_h: bool, insets: [f64; 4]) -> CGSize {
        let [top, left, bottom, right] = insets;
        let inner = CGSize { width: (s.width - left - right).max(0.0), height: (s.height - top - bottom).max(0.0) };
        let origin = CGPoint { x: at.x + left, y: at.y + top };
        let first = (self.places.len(), self.next);
        let provider = props::load(g, "itemProvider") as Id;
        if !provider.is_null() {
            for c in list(call(provider, &[environment(inner, [0.0; 4]) as u64]) as Id) {
                if !self.left() {
                    break;
                }
                let [x, y, w, h] = quad(c, "contentInsets");
                let mut p = item((self.section, self.next), CGRect::new(origin.x + x, origin.y + y, w, h));
                p.z = number(c, "zIndex") as isize;
                self.next += 1;
                self.places.push(p);
            }
            return s;
        }
        let along_x = props::load(g, "alongX") != 0;
        let subitems = list(send(g, "subitems", &[]));
        let count = props::load(g, "count") as usize;
        let (gap, gives) = spacing_of(send(g, "interItemSpacing", &[]));
        let long_room = if along_x { inner.width } else { inner.height };
        let wide_room = if along_x { inner.height } else { inner.width };
        let (long_guess, wide_guess) = if along_x { (guess_w, guess_h) } else { (guess_h, guess_w) };
        // So many alike share the length there is.
        let forced = (count > 0).then(|| {
            let each = ((long_room - gap * (count - 1) as f64) / count as f64).max(0.0);
            if along_x { CGSize { width: each, height: 0.0 } } else { CGSize { width: 0.0, height: each } }
        });
        let (mut along, mut across, mut line_wide, mut longest) = (0.0, 0.0, 0.0f64, 0.0f64);
        // What is on this line, to share out what is left over: where each begins in `places`, and the flexible spaces before it.
        let mut line: Vec<(usize, usize)> = Vec::new();
        let mut flexible = 0;
        let mut k = 0;
        let settle = |this: &mut Self, line: &mut Vec<(usize, usize)>, flexible: usize, used: f64| {
            let spare = long_room - used;
            if flexible > 0 && spare > 0.0 && !long_guess {
                let each = spare / flexible as f64;
                for n in 0..line.len() {
                    let end = line.get(n + 1).map_or(this.places.len(), |l| l.0);
                    let by = each * line[n].1 as f64;
                    this.places[line[n].0..end].iter_mut().for_each(|p| if along_x { p.frame.origin.x += by } else { p.frame.origin.y += by });
                }
            }
            line.clear();
        };
        while self.left() && !subitems.is_empty() && (count == 0 || k < count) {
            let i = subitems[k % subitems.len()];
            let [before, after] = around(i, along_x);
            let mark = (self.places.len(), self.next);
            let lead = if line.is_empty() { 0.0 } else { gap };
            let at = |along: f64, across: f64| if along_x { CGPoint { x: origin.x + along, y: origin.y + across } } else { CGPoint { x: origin.x + across, y: origin.y + along } };
            let mut from = along + lead + before.0;
            let mut took = self.lay(i, at(from, across), inner, forced);
            let (mut long, mut wide) = if along_x { (took.width, took.height) } else { (took.height, took.width) };
            if !line.is_empty() && !long_guess && count == 0 && from + long + after.0 > long_room + 0.5 {
                // It goes on the next line, if there is room for one.
                self.places.truncate(mark.0);
                self.next = mark.1;
                settle(self, &mut line, flexible, along);
                let below = across + line_wide + if wide_guess { gap } else { 0.0 };
                if !wide_guess && below + wide > wide_room + 0.5 {
                    break;
                }
                (across, line_wide, flexible) = (below, 0.0, 0);
                from = before.0;
                took = self.lay(i, at(from, across), inner, forced);
                (long, wide) = if along_x { (took.width, took.height) } else { (took.height, took.width) };
            } else if !line.is_empty() && gives {
                flexible += 1;
            }
            flexible += before.1 as usize;
            line.push((mark.0, flexible));
            flexible += after.1 as usize;
            along = from + long + after.0;
            longest = longest.max(along);
            line_wide = line_wide.max(wide);
            k += 1;
            if long + wide <= 0.0 && k > self.count {
                break;
            }
        }
        settle(self, &mut line, flexible, along);
        let wide = across + line_wide;
        let (w, h) = if along_x { (longest, wide) } else { (wide, longest) };
        let size = CGSize { width: if guess_w { w + left + right } else { s.width }, height: if guess_h { h + top + bottom } else { s.height } };
        if self.next == first.1 {
            self.next += usize::from(self.left() && self.places.len() > first.0);
        }
        self.extras(g, (self.section, first.1), CGRect::new(at.x, at.y, size.width, size.height));
        size
    }
}
/// Where something hung on a rectangle goes: `NSDirectionalRectEdge` says which sides.
fn hung(r: CGRect, s: CGSize, on: Id, by: Id) -> CGRect {
    const TOP: usize = 1;
    const LEADING: usize = 2;
    const BOTTOM: usize = 4;
    const TRAILING: usize = 8;
    let share = |e: usize, near: usize, far: usize| if e & near != 0 { 0.0 } else if e & far != 0 { 1.0 } else { 0.5 };
    let offset = |a: Id, s: CGSize| {
        let [x, y, ..] = quad(a, "offset");
        if props::load(a, "parts") != 0 { (x * s.width, y * s.height) } else { (x, y) }
    };
    let e = number(on, "edges");
    let (fx, fy) = (share(e, LEADING, TRAILING), share(e, TOP, BOTTOM));
    let (dx, dy) = offset(on, r.size);
    let (x, y) = (r.origin.x + r.size.width * fx + dx, r.origin.y + r.size.height * fy + dy);
    if by.is_null() {
        return CGRect::new(x - s.width * fx, y - s.height * fy, s.width, s.height);
    }
    let e = number(by, "edges");
    let (dx, dy) = offset(by, s);
    CGRect::new(x - s.width * share(e, LEADING, TRAILING) - dx, y - s.height * share(e, TOP, BOTTOM) - dy, s.width, s.height)
}
fn environment(s: CGSize, insets: [f64; 4]) -> Id {
    let c = new("_ObuntuLayoutContainer");
    set_quad(c, "itemSize", [s.width, s.height, 0.0, 0.0]);
    set_quad(c, "contentInsets", insets);
    let e = new("_ObuntuLayoutEnvironment");
    props::store(e, "container", Kind::Strong, c as u64);
    e
}
extern "C-unwind" fn en_effective(c: Id, _: Sel) -> CGSize {
    let (s, [t, l, b, r]) = (size(c, "itemSize"), quad(c, "contentInsets"));
    CGSize { width: s.width - l - r, height: s.height - t - b }
}
/// Which end of a section something on its edge is at.
fn at_end(alignment: usize) -> bool {
    matches!(alignment, 4..=6)
}
extern "C-unwind" fn co_prepare(l: Id, _: Sel) {
    let config = send(l, "configuration", &[]);
    let way = Way(number(config, "scrollDirection") == 1);
    let room = room(l);
    let (long_room, wide) = way.parts(room);
    let known = plan(l, |p| p.measured.clone());
    let (only, provider) = (props::load(l, "section") as Id, props::load(l, "sectionProvider") as Id);
    let mut places: Vec<Place> = Vec::new();
    let mut guessed = std::collections::HashSet::new();
    let mut at = 0.0;
    let gap = real(config, "interSectionSpacing", 0.0);
    // Something along an edge: how long it is, once it is measured.
    let along_edge = |b: Id, path: Path, room: CGSize, guessed: &mut std::collections::HashSet<Key>| {
        let (mut s, guess_w, guess_h) = extent(b, room);
        let key = (string(send(b, "elementKind", &[])), path);
        if guess_w || guess_h {
            if let Some(k) = known.get(&key) {
                s = CGSize { width: if guess_w { k.width } else { s.width }, height: if guess_h { k.height } else { s.height } };
            }
            guessed.insert(key);
        }
        s
    };
    let put = |b: Id, path: Path, s: CGSize, along: f64, side: [f64; 2], places: &mut Vec<Place>| {
        let (long, across) = way.parts(s);
        // 2 to 4 are on the leading side, 6 to 8 on the trailing one.
        let spare = side[1] - across;
        let x = side[0] + match number(b, "alignment") { 2..=4 => 0.0, 6..=8 => spare, _ => spare * 0.5 };
        let [dx, dy, ..] = quad(b, "offset");
        let mut frame = way.rect(along, x, long, across);
        (frame.origin.x, frame.origin.y) = (frame.origin.x + dx, frame.origin.y + dy);
        places.push(Place { kind: string(send(b, "elementKind", &[])), category: SUPPLEMENTARY, path, frame, z: number(b, "zIndex") as isize, pin: None, rides: false });
        places.len() - 1
    };
    let edges = list(send(config, "boundarySupplementaryItems", &[]));
    let mut pinned: Vec<(usize, f64, bool)> = Vec::new();
    for (k, &b) in edges.iter().enumerate().filter(|(_, &b)| !at_end(number(b, "alignment"))) {
        let s = along_edge(b, (k, ALONE), room, &mut guessed);
        let p = put(b, (k, ALONE), s, at, [0.0, wide], &mut places);
        if yes(b, "pinToVisibleBounds") {
            pinned.push((p, at, false));
        }
        at += way.parts(s).0;
    }
    let all = counts(l);
    for (s, &n) in all.iter().enumerate() {
        let section = if only.is_null() { call(provider, &[s as u64, environment(room, [0.0; 4]) as u64]) as Id } else { only };
        if section.is_null() {
            continue;
        }
        let start = at;
        let insets = quad(section, "contentInsets");
        let [before, after, left, right] = way.sides(insets);
        let inner_wide = (wide - left - right).max(0.0);
        let inner = way.size((long_room - before - after).max(0.0), inner_wide);
        let follows = yes(section, "supplementariesFollowContentInsets");
        let side = if follows { [left, inner_wide] } else { [0.0, wide] };
        let outer = way.size(long_room, side[1]);
        let boundary = list(send(section, "boundarySupplementaryItems", &[]));
        let mut pins: Vec<(usize, bool)> = Vec::new();
        for &b in boundary.iter().filter(|&&b| !at_end(number(b, "alignment"))) {
            let size = along_edge(b, (s, 0), outer, &mut guessed);
            let p = put(b, (s, 0), size, at, side, &mut places);
            if yes(b, "pinToVisibleBounds") {
                pins.push((p, false));
            }
            if yes(b, "extendsBoundary") {
                at += way.parts(size).0;
            }
        }
        at += before;
        let group = send(section, "group", &[]);
        let between = real(section, "interGroupSpacing", 0.0);
        let how = number(section, "orthogonalScrollingBehavior");
        let mut f = Filler { section: s, next: 0, count: n, known: &known, guessed: std::mem::take(&mut guessed), places: Vec::new() };
        let (mut along, mut across, mut tallest) = (0.0, 0.0, 0.0f64);
        let mut stops = Vec::new();
        while f.left() && !group.is_null() {
            let had = f.next;
            let from = way.rect(at + along, left + across, 0.0, 0.0).origin;
            let (long, wide) = way.parts(f.lay(group, from, inner, None));
            if f.next == had {
                break;
            }
            if how == 0 {
                along += long + between;
            } else {
                stops.push(across);
                across += wide + between;
                tallest = tallest.max(long);
            }
        }
        guessed = f.guessed;
        let long = if how == 0 { (along - between).max(0.0) } else { tallest };
        if how == 0 {
            plan(l, |p| p.lanes.remove(&s));
        } else {
            f.places.iter_mut().for_each(|p| p.rides = true);
            const PAGES: usize = 3;
            const CENTRED: usize = 5;
            let total = across - between + left + right;
            if how == PAGES {
                stops = (0..).map(|k| k as f64 * wide).take_while(|&x| x < total).collect();
            } else if how == CENTRED {
                let each = stops.get(1).map_or(inner_wide, |s| s - between);
                stops.iter_mut().for_each(|x| *x = (*x + left + each * 0.5 - wide * 0.5).max(0.0));
            }
            keep_lane(l, s, Lane { room: way.rect(at, 0.0, long, wide), long: total, stops, how, ..Lane::default() });
        }
        places.append(&mut f.places);
        at += long + after;
        for &b in boundary.iter().filter(|&&b| at_end(number(b, "alignment"))) {
            let size = along_edge(b, (s, 0), outer, &mut guessed);
            let extends = yes(b, "extendsBoundary");
            let p = put(b, (s, 0), size, if extends { at } else { at - way.parts(size).0 }, side, &mut places);
            if yes(b, "pinToVisibleBounds") {
                pins.push((p, true));
            }
            if extends {
                at += way.parts(size).0;
            }
        }
        for (p, end) in pins {
            (places[p].pin, places[p].z) = (Some((start, at, end)), places[p].z.max(1));
        }
        for d in list(send(section, "decorationItems", &[])) {
            let frame = inset(way.rect(start, 0.0, at - start, wide), quad(d, "contentInsets"));
            places.push(Place { kind: string(send(d, "elementKind", &[])), category: DECORATION, path: (s, 0), frame, z: number(d, "zIndex") as isize - 1, pin: None, rides: false });
        }
        if s + 1 < all.len() {
            at += gap;
        }
    }
    for (k, &b) in edges.iter().enumerate().filter(|(_, &b)| at_end(number(b, "alignment"))) {
        let s = along_edge(b, (k, ALONE), room, &mut guessed);
        let p = put(b, (k, ALONE), s, at, [0.0, wide], &mut places);
        if yes(b, "pinToVisibleBounds") {
            pinned.push((p, 0.0, true));
        }
        at += way.parts(s).0;
    }
    for (p, from, end) in pinned {
        (places[p].pin, places[p].z) = (Some((from, at, end)), places[p].z.max(2));
    }
    props::store(l, "scrollDirection", Kind::Int, way.0 as u64);
    let total = way.size(at, wide);
    plan(l, |p| (p.places, p.size, p.guessed) = (places, total, guessed));
}
fn co_keep(l: Id, section: Id, provider: Id, config: Id) -> Id {
    props::store(l, "section", Kind::Strong, section as u64);
    props::store(l, "sectionProvider", Kind::Strong, keep_block(provider).get() as u64);
    props::store(l, "configuration", Kind::Strong, if config.is_null() { new("NSCollectionViewCompositionalLayoutConfiguration") } else { config } as u64);
    l
}
extern "C-unwind" fn co_section(l: Id, _: Sel, s: Id) -> Id {
    co_keep(send(l, "init", &[]), s, NIL, NIL)
}
extern "C-unwind" fn co_section_config(l: Id, _: Sel, s: Id, c: Id) -> Id {
    co_keep(send(l, "init", &[]), s, NIL, c)
}
extern "C-unwind" fn co_provider(l: Id, _: Sel, p: Id) -> Id {
    co_keep(send(l, "init", &[]), NIL, p, NIL)
}
extern "C-unwind" fn co_provider_config(l: Id, _: Sel, p: Id, c: Id) -> Id {
    co_keep(send(l, "init", &[]), NIL, p, c)
}
extern "C-unwind" fn co_set_config(l: Id, _: Sel, c: Id) {
    props::store(l, "configuration", Kind::Strong, c as u64);
    changed(l);
}

// What a compositional layout is told.

extern "C-unwind" fn sz_new(_: Id, _: Sel, w: Id, h: Id) -> Id {
    let s = new("NSCollectionLayoutSize");
    props::store(s, "widthDimension", Kind::Strong, w as u64);
    props::store(s, "heightDimension", Kind::Strong, h as u64);
    s
}
extern "C-unwind" fn sp_new<const F: u64>(_: Id, _: Sel, v: f64) -> Id {
    let s = new("NSCollectionLayoutSpacing");
    props::store(s, "spacing", Kind::Real, v.to_bits());
    props::store(s, "flexible", Kind::Int, F);
    s
}
extern "C-unwind" fn es_new(_: Id, _: Sel, leading: Id, top: Id, trailing: Id, bottom: Id) -> Id {
    let s = new("NSCollectionLayoutEdgeSpacing");
    for (k, v) in [("leading", leading), ("top", top), ("trailing", trailing), ("bottom", bottom)] {
        props::store(s, k, Kind::Strong, v as u64);
    }
    s
}
fn with_size(name: &str, s: Id) -> Id {
    let i = new(name);
    props::store(i, "layoutSize", Kind::Strong, s as u64);
    i
}
extern "C-unwind" fn it_new(_: Id, _: Sel, s: Id) -> Id {
    with_size("NSCollectionLayoutItem", s)
}
extern "C-unwind" fn it_with(_: Id, _: Sel, s: Id, extras: Id) -> Id {
    let i = with_size("NSCollectionLayoutItem", s);
    props::store(i, "supplementaryItems", Kind::Copy, extras as u64);
    i
}
fn new_group(s: Id, subitems: Id, count: usize, along_x: bool) -> Id {
    let g = with_size("NSCollectionLayoutGroup", s);
    props::store(g, "subitems", Kind::Copy, subitems as u64);
    props::store(g, "count", Kind::Int, count as u64);
    props::store(g, "alongX", Kind::Int, along_x as u64);
    g
}
extern "C-unwind" fn gp_count<const X: bool>(_: Id, _: Sel, s: Id, i: Id, n: usize) -> Id {
    new_group(s, array(vec![i]), n, X)
}
extern "C-unwind" fn gp_items<const X: bool>(_: Id, _: Sel, s: Id, i: Id) -> Id {
    new_group(s, i, 0, X)
}
extern "C-unwind" fn gp_custom(_: Id, _: Sel, s: Id, provider: Id) -> Id {
    let g = new_group(s, array(Vec::new()), 0, true);
    props::store(g, "itemProvider", Kind::Strong, keep_block(provider).get() as u64);
    g
}
extern "C-unwind" fn cu_new(_: Id, _: Sel, r: CGRect) -> Id {
    let c = new("NSCollectionLayoutGroupCustomItem");
    set_quad(c, "contentInsets", [r.origin.x, r.origin.y, r.size.width, r.size.height]);
    c
}
extern "C-unwind" fn cu_new_z(c: Id, s: Sel, r: CGRect, z: usize) -> Id {
    let c = cu_new(c, s, r);
    props::store(c, "zIndex", Kind::Int, z as u64);
    c
}
extern "C-unwind" fn se_new(_: Id, _: Sel, g: Id) -> Id {
    let s = new("NSCollectionLayoutSection");
    props::store(s, "group", Kind::Strong, g as u64);
    s
}
fn new_extra(name: &str, s: Id, kind: Id) -> Id {
    let i = with_size(name, s);
    props::store(i, "elementKind", Kind::Copy, kind as u64);
    props::store(i, "zIndex", Kind::Int, 1);
    i
}
extern "C-unwind" fn su_new(c: Id, s: Sel, size: Id, kind: Id, on: Id) -> Id {
    su_new_by(c, s, size, kind, on, NIL)
}
extern "C-unwind" fn su_new_by(_: Id, _: Sel, size: Id, kind: Id, on: Id, by: Id) -> Id {
    let i = new_extra("NSCollectionLayoutSupplementaryItem", size, kind);
    props::store(i, "containerAnchor", Kind::Strong, on as u64);
    props::store(i, "itemAnchor", Kind::Strong, by as u64);
    i
}
extern "C-unwind" fn bo_new(c: Id, s: Sel, size: Id, kind: Id, alignment: usize) -> Id {
    bo_new_at(c, s, size, kind, alignment, CGPoint { x: 0.0, y: 0.0 })
}
extern "C-unwind" fn bo_new_at(_: Id, _: Sel, size: Id, kind: Id, alignment: usize, at: CGPoint) -> Id {
    let i = new_extra("NSCollectionLayoutBoundarySupplementaryItem", size, kind);
    props::store(i, "alignment", Kind::Int, alignment as u64);
    set_quad(i, "offset", [at.x, at.y, 0.0, 0.0]);
    i
}
extern "C-unwind" fn de_new(_: Id, _: Sel, kind: Id) -> Id {
    let i = new("NSCollectionLayoutDecorationItem");
    props::store(i, "elementKind", Kind::Copy, kind as u64);
    i
}
extern "C-unwind" fn an_new(_: Id, _: Sel, edges: usize) -> Id {
    let a = new("NSCollectionLayoutAnchor");
    props::store(a, "edges", Kind::Int, edges as u64);
    a
}
extern "C-unwind" fn an_at<const PARTS: u64>(c: Id, s: Sel, edges: usize, at: CGPoint) -> Id {
    let a = an_new(c, s, edges);
    set_quad(a, "offset", [at.x, at.y, 0.0, 0.0]);
    props::store(a, "parts", Kind::Int, PARTS);
    a
}
extern "C-unwind" fn an_parts<const PARTS: u64>(a: Id, _: Sel) -> bool {
    props::load(a, "parts") == PARTS
}

// ---------------------------------------------------------------- Interface files

/// Reads a layout an interface file has.
pub(crate) fn from_nib(archive: &crate::nib::NibArchive<'_>, i: usize) -> Id {
    let obj = archive.objects[i].class_name;
    let own = archive.resolve_string_field(i, "NSClassName").filter(|_| obj == "NSClassSwapper");
    let mut c = own.as_deref().map_or(NIL, class);
    if c.is_null() {
        c = class(&archive.resolve_string_field(i, "NSOriginalClassName").unwrap_or_else(|| obj.to_owned()));
    }
    if c.is_null() {
        return NIL;
    }
    let l = objc_autorelease(send(send(c, "alloc", &[]), "init", &[]));
    for (k, name) in [("minimumInteritemSpacing", "NSInteritemSpacing"), ("minimumLineSpacing", "NSLineSpacing"), ("minimumInteritemSpacing", "NSMinimumInteritemSpacing"), ("minimumLineSpacing", "NSMinimumLineSpacing")] {
        if let Some(v) = archive.resolve_real_field(i, name) {
            props::store(l, k, Kind::Real, v.to_bits());
        }
    }
    // Sizes are values that hold their numbers as text, or as plain text.
    let numbers = |name: &str| -> Option<[f64; 4]> {
        let v = archive.resolve_obj_field(i, name);
        let said = v.and_then(|v| ["NS.sizeval", "NS.edgeval", "NS.rectval", "NS.pointval"].iter().find_map(|k| archive.resolve_string_field(v, k))).or_else(|| archive.resolve_string_field(i, name))?;
        let mut n = said.split(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | 'e'))).filter_map(|n| n.parse().ok());
        Some([n.next()?, n.next()?, n.next().unwrap_or(0.0), n.next().unwrap_or(0.0)])
    };
    for (k, name) in [("itemSize", "NSItemSize"), ("headerReferenceSize", "NSHeaderReferenceSize"), ("footerReferenceSize", "NSFooterReferenceSize"), ("sectionInset", "NSSectionInset"), ("estimatedItemSize", "NSEstimatedItemSize"), ("minimumItemSize", "NSMinimumItemSize"), ("maximumItemSize", "NSMaximumItemSize"), ("margins", "NSMargins")] {
        if let Some(v) = numbers(name) {
            set_quad(l, k, v);
        }
    }
    for (k, name) in [("scrollDirection", "NSScrollDirection"), ("maximumNumberOfRows", "NSMaximumNumberOfRows"), ("maximumNumberOfColumns", "NSMaximumNumberOfColumns")] {
        if let Some(v) = archive.resolve_int_field(i, name) {
            props::store(l, k, Kind::Int, v as u64);
        }
    }
    for (k, name) in [("sectionHeadersPinToVisibleBounds", "NSSectionHeadersPinToVisibleBounds"), ("sectionFootersPinToVisibleBounds", "NSSectionFootersPinToVisibleBounds")] {
        if let Some(v) = archive.resolve_bool_field(i, name) {
            props::store(l, k, Kind::Int, v as u64);
        }
    }
    l
}
/// A layout for a view of the older kind, which says the sizes itself.
pub(crate) fn grid(least: CGSize, most: CGSize, columns: usize, rows: usize) -> Id {
    let l = new("NSCollectionViewGridLayout");
    set_quad(l, "minimumItemSize", [least.width, least.height, 0.0, 0.0]);
    set_quad(l, "maximumItemSize", [most.width, most.height, 0.0, 0.0]);
    props::store(l, "maximumNumberOfColumns", Kind::Int, columns as u64);
    props::store(l, "maximumNumberOfRows", Kind::Int, rows as u64);
    l
}

pub(crate) fn register() {
    use obuntu_abi_foundation::payload::{override_class_method, override_method, subclass};
    let replace = |c: Id, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    let makers = |c: Id, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| override_class_method(c as *mut _, s, f));
    let has = |c: Id, kind: Kind, keys: &[(&'static str, u64)]| keys.iter().for_each(|&(k, usual)| props::property(c as *mut _, k, kind, None, usual));

    let a = subclass("NSCollectionViewLayoutAttributes", "NSObject");
    makers(a, &[
        ("layoutAttributesForItemWithIndexPath:", at_item as P),
        ("layoutAttributesForSupplementaryViewOfKind:withIndexPath:", at_extra as P),
        ("layoutAttributesForDecorationViewOfKind:withIndexPath:", at_decoration as P),
        ("layoutAttributesForInterItemGapBeforeIndexPath:", at_gap as P),
    ]);
    replace(a, &[
        ("frame", at_frame as P), ("setFrame:", at_set_frame as P), ("size", at_size as P), ("setSize:", at_set_size as P),
        ("alpha", at_alpha as P), ("setAlpha:", at_set_alpha as P), ("zIndex", at_z as P), ("setZIndex:", at_set_z as P),
        ("isHidden", at_hidden as P), ("setHidden:", at_set_hidden as P), ("indexPath", at_path as P), ("setIndexPath:", at_set_path as P),
        ("representedElementKind", at_kind as P), ("representedElementCategory", at_category as P), ("copyWithZone:", at_copy as P),
    ]);

    let c = subclass("NSCollectionViewLayoutInvalidationContext", "NSObject");
    has(c, Kind::Int, &[("invalidateEverything", 0), ("invalidateDataSourceCounts", 0)]);
    has(c, Kind::Copy, &[("invalidatedItemIndexPaths", 0), ("invalidatedSupplementaryIndexPaths", 0), ("invalidatedDecorationIndexPaths", 0)]);
    let c = subclass("NSCollectionViewFlowLayoutInvalidationContext", "NSCollectionViewLayoutInvalidationContext");
    has(c, Kind::Int, &[("invalidateFlowLayoutDelegateMetrics", 1), ("invalidateFlowLayoutAttributes", 1)]);

    let l = subclass("NSCollectionViewLayout", "NSObject");
    has(l, Kind::Assign, &[("collectionView", 0)]);
    makers(l, &[("layoutAttributesClass", la_attributes_class as P), ("invalidationContextClass", la_context_class as P)]);
    replace(l, &[
        ("prepareLayout", la_nothing as P),
        ("invalidateLayout", la_invalidate as P),
        ("invalidateLayoutWithContext:", la_invalidate_with as P),
        ("collectionViewContentSize", la_content as P),
        ("layoutAttributesForElementsInRect:", la_in as P),
        ("layoutAttributesForItemAtIndexPath:", la_item as P),
        ("layoutAttributesForSupplementaryViewOfKind:atIndexPath:", la_extra as P),
        ("layoutAttributesForDecorationViewOfKind:atIndexPath:", la_decoration as P),
        ("layoutAttributesForInterItemGapBeforeIndexPath:", la_gap as P),
        ("layoutAttributesForDropTargetAtPoint:", la_drop as P),
        ("shouldInvalidateLayoutForBoundsChange:", la_should as P),
        ("invalidationContextForBoundsChange:", la_context as P),
        ("shouldInvalidateLayoutForPreferredLayoutAttributes:withOriginalAttributes:", la_no as P),
        ("invalidationContextForPreferredLayoutAttributes:withOriginalAttributes:", la_preferred_context as P),
        ("targetContentOffsetForProposedContentOffset:", la_offset as P),
        ("targetContentOffsetForProposedContentOffset:withScrollingVelocity:", la_offset_fast as P),
        ("initialLayoutAttributesForAppearingItemAtIndexPath:", la_come_item as P),
        ("finalLayoutAttributesForDisappearingItemAtIndexPath:", la_come_item as P),
        ("initialLayoutAttributesForAppearingSupplementaryElementOfKind:atIndexPath:", la_come_extra as P),
        ("finalLayoutAttributesForDisappearingSupplementaryElementOfKind:atIndexPath:", la_come_extra as P),
        ("finalizeCollectionViewUpdates", la_nothing as P),
        ("prepareForCollectionViewUpdates:", la_nothing as P),
        ("registerClass:forDecorationViewOfKind:", la_register as P),
        ("registerNib:forDecorationViewOfKind:", la_register as P),
    ]);

    let f = subclass("NSCollectionViewFlowLayout", "NSCollectionViewLayout");
    has(f, Kind::Real, &[("minimumLineSpacing", 10f64.to_bits()), ("minimumInteritemSpacing", 10f64.to_bits())]);
    has(f, Kind::Int, &[("scrollDirection", 0), ("sectionHeadersPinToVisibleBounds", 0), ("sectionFootersPinToVisibleBounds", 0)]);
    makers(f, &[("invalidationContextClass", fl_context_class as P)]);
    replace(f, &[
        ("prepareLayout", fl_prepare as P),
        ("setMinimumLineSpacing:", put_real::<0> as P), ("setMinimumInteritemSpacing:", put_real::<1> as P),
        ("setScrollDirection:", put_whole::<0> as P), ("setSectionHeadersPinToVisibleBounds:", put_whole::<1> as P), ("setSectionFootersPinToVisibleBounds:", put_whole::<2> as P),
        ("sectionInset", get_quad::<0> as P), ("setSectionInset:", put_quad::<0> as P),
        ("itemSize", get_size::<1> as P), ("setItemSize:", put_size::<1> as P),
        ("headerReferenceSize", get_size::<2> as P), ("setHeaderReferenceSize:", put_size::<2> as P),
        ("footerReferenceSize", get_size::<3> as P), ("setFooterReferenceSize:", put_size::<3> as P),
        ("estimatedItemSize", get_size::<6> as P), ("setEstimatedItemSize:", put_size::<6> as P),
        ("sectionAtIndexIsCollapsed:", fl_folded as P), ("collapseSectionAtIndex:", fl_fold as P), ("expandSectionAtIndex:", fl_unfold as P),
    ]);

    let g = subclass("NSCollectionViewGridLayout", "NSCollectionViewLayout");
    has(g, Kind::Real, &[("minimumLineSpacing", 0), ("minimumInteritemSpacing", 0)]);
    has(g, Kind::Int, &[("maximumNumberOfRows", 0), ("maximumNumberOfColumns", 0)]);
    has(g, Kind::Copy, &[("backgroundColors", 0)]);
    replace(g, &[
        ("prepareLayout", gr_prepare as P),
        ("setMinimumLineSpacing:", put_real::<0> as P), ("setMinimumInteritemSpacing:", put_real::<1> as P),
        ("setMaximumNumberOfRows:", put_whole::<3> as P), ("setMaximumNumberOfColumns:", put_whole::<4> as P),
        ("margins", get_quad::<5> as P), ("setMargins:", put_quad::<5> as P),
        ("minimumItemSize", get_size::<7> as P), ("setMinimumItemSize:", put_size::<7> as P),
        ("maximumItemSize", get_size::<8> as P), ("setMaximumItemSize:", put_size::<8> as P),
    ]);

    let o = subclass("NSCollectionViewCompositionalLayout", "NSCollectionViewLayout");
    has(o, Kind::Strong, &[("configuration", 0)]);
    replace(o, &[
        ("prepareLayout", co_prepare as P),
        ("initWithSection:", co_section as P), ("initWithSection:configuration:", co_section_config as P),
        ("initWithSectionProvider:", co_provider as P), ("initWithSectionProvider:configuration:", co_provider_config as P),
        ("setConfiguration:", co_set_config as P),
    ]);
    let c = subclass("NSCollectionViewCompositionalLayoutConfiguration", "NSObject");
    has(c, Kind::Int, &[("scrollDirection", 0)]);
    has(c, Kind::Real, &[("interSectionSpacing", 0)]);
    has(c, Kind::Copy, &[("boundarySupplementaryItems", 0)]);

    let d = subclass("NSCollectionLayoutDimension", "NSObject");
    has(d, Kind::Real, &[("dimension", 0)]);
    makers(d, &[("fractionalWidthDimension:", di_new::<{ Unit::OfWidth as usize }> as P), ("fractionalHeightDimension:", di_new::<{ Unit::OfHeight as usize }> as P), ("absoluteDimension:", di_new::<{ Unit::Points as usize }> as P), ("estimatedDimension:", di_new::<{ Unit::Guess as usize }> as P)]);
    replace(d, &[("isFractionalWidth", di_is::<{ Unit::OfWidth as usize }> as P), ("isFractionalHeight", di_is::<{ Unit::OfHeight as usize }> as P), ("isAbsolute", di_is::<{ Unit::Points as usize }> as P), ("isEstimated", di_is::<{ Unit::Guess as usize }> as P), ("copyWithZone:", same as P)]);
    let s = subclass("NSCollectionLayoutSize", "NSObject");
    has(s, Kind::Strong, &[("widthDimension", 0), ("heightDimension", 0)]);
    makers(s, &[("sizeWithWidthDimension:heightDimension:", sz_new as P)]);
    replace(s, &[("copyWithZone:", same as P)]);
    let s = subclass("NSCollectionLayoutSpacing", "NSObject");
    has(s, Kind::Real, &[("spacing", 0)]);
    props::property(s as *mut _, "flexible", Kind::Int, Some("isFlexibleSpacing"), 0);
    makers(s, &[("flexibleSpacing:", sp_new::<1> as P), ("fixedSpacing:", sp_new::<0> as P)]);
    replace(s, &[("copyWithZone:", same as P)]);
    let s = subclass("NSCollectionLayoutEdgeSpacing", "NSObject");
    has(s, Kind::Strong, &[("leading", 0), ("top", 0), ("trailing", 0), ("bottom", 0)]);
    makers(s, &[("spacingForLeading:top:trailing:bottom:", es_new as P)]);
    replace(s, &[("copyWithZone:", same as P)]);

    let i = subclass("NSCollectionLayoutItem", "NSObject");
    has(i, Kind::Strong, &[("layoutSize", 0), ("edgeSpacing", 0)]);
    has(i, Kind::Copy, &[("supplementaryItems", 0)]);
    makers(i, &[("itemWithLayoutSize:", it_new as P), ("itemWithLayoutSize:supplementaryItems:", it_with as P)]);
    replace(i, &[("contentInsets", get_quad::<4> as P), ("setContentInsets:", put_quad::<4> as P)]);
    let g = subclass("NSCollectionLayoutGroup", "NSCollectionLayoutItem");
    has(g, Kind::Strong, &[("interItemSpacing", 0)]);
    has(g, Kind::Copy, &[("subitems", 0)]);
    makers(g, &[
        ("horizontalGroupWithLayoutSize:subitem:count:", gp_count::<true> as P), ("horizontalGroupWithLayoutSize:repeatingSubitem:count:", gp_count::<true> as P), ("horizontalGroupWithLayoutSize:subitems:", gp_items::<true> as P),
        ("verticalGroupWithLayoutSize:subitem:count:", gp_count::<false> as P), ("verticalGroupWithLayoutSize:repeatingSubitem:count:", gp_count::<false> as P), ("verticalGroupWithLayoutSize:subitems:", gp_items::<false> as P),
        ("customGroupWithLayoutSize:itemProvider:", gp_custom as P),
    ]);
    let u = subclass("NSCollectionLayoutGroupCustomItem", "NSObject");
    has(u, Kind::Int, &[("zIndex", 0)]);
    makers(u, &[("customItemWithFrame:", cu_new as P), ("customItemWithFrame:zIndex:", cu_new_z as P)]);
    replace(u, &[("frame", get_quad::<4> as P), ("copyWithZone:", same as P)]);
    let s = subclass("NSCollectionLayoutSection", "NSObject");
    has(s, Kind::Strong, &[("group", 0)]);
    has(s, Kind::Real, &[("interGroupSpacing", 0)]);
    has(s, Kind::Int, &[("orthogonalScrollingBehavior", 0), ("supplementariesFollowContentInsets", 1)]);
    has(s, Kind::Copy, &[("boundarySupplementaryItems", 0), ("decorationItems", 0)]);
    makers(s, &[("sectionWithGroup:", se_new as P)]);
    replace(s, &[("contentInsets", get_quad::<4> as P), ("setContentInsets:", put_quad::<4> as P)]);
    let s = subclass("NSCollectionLayoutSupplementaryItem", "NSCollectionLayoutItem");
    has(s, Kind::Copy, &[("elementKind", 0)]);
    has(s, Kind::Int, &[("zIndex", 0)]);
    has(s, Kind::Strong, &[("containerAnchor", 0), ("itemAnchor", 0)]);
    makers(s, &[("supplementaryItemWithLayoutSize:elementKind:containerAnchor:", su_new as P), ("supplementaryItemWithLayoutSize:elementKind:containerAnchor:itemAnchor:", su_new_by as P)]);
    let b = subclass("NSCollectionLayoutBoundarySupplementaryItem", "NSCollectionLayoutSupplementaryItem");
    has(b, Kind::Int, &[("alignment", 1), ("extendsBoundary", 1), ("pinToVisibleBounds", 0)]);
    makers(b, &[("boundarySupplementaryItemWithLayoutSize:elementKind:alignment:", bo_new as P), ("boundarySupplementaryItemWithLayoutSize:elementKind:alignment:absoluteOffset:", bo_new_at as P)]);
    replace(b, &[("offset", get_size::<9> as P)]);
    let d = subclass("NSCollectionLayoutDecorationItem", "NSCollectionLayoutItem");
    has(d, Kind::Copy, &[("elementKind", 0)]);
    has(d, Kind::Int, &[("zIndex", 0)]);
    makers(d, &[("backgroundDecorationItemWithElementKind:", de_new as P)]);
    let n = subclass("NSCollectionLayoutAnchor", "NSObject");
    has(n, Kind::Int, &[("edges", 0)]);
    makers(n, &[("layoutAnchorWithEdges:", an_new as P), ("layoutAnchorWithEdges:absoluteOffset:", an_at::<0> as P), ("layoutAnchorWithEdges:fractionalOffset:", an_at::<1> as P)]);
    replace(n, &[("offset", get_size::<9> as P), ("isAbsoluteOffset", an_parts::<0> as P), ("isFractionalOffset", an_parts::<1> as P), ("copyWithZone:", same as P)]);
    let v = subclass("_ObuntuLayoutContainer", "NSObject");
    replace(v, &[("contentSize", get_size::<1> as P), ("effectiveContentSize", en_effective as P), ("contentInsets", get_quad::<4> as P), ("effectiveContentInsets", get_quad::<4> as P)]);
    let e = subclass("_ObuntuLayoutEnvironment", "NSObject");
    has(e, Kind::Strong, &[("container", 0)]);
}
