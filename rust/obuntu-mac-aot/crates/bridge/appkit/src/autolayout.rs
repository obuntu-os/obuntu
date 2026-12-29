//! Auto Layout: `NSLayoutConstraint`, anchors, `NSLayoutGuide` and `NSStackView`.
//!
//! A window's views are laid out together, just before they are shown or when asked: every
//! equation there is goes to the [`crate::solver`], and views move to where it puts them.
//! Edges are measured from the top left corner of the topmost view, y counting down.

use crate::controls::view;
use crate::solver::{Equation, Relation, Solver, REQUIRED};
use crate::state::{store, view_is_flipped};
use crate::views::change_view_frame;
use crate::window::windows;
use obuntu_abi_darwin::guest_call::{call_c_for_four, call_c_for_pair};
use obuntu_abi_foundation::collections::nsarray_to_vec;
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::{CGPoint, CGRect, CGSize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::Mutex;

/// `NSLayoutAttribute`.
const LEFT: usize = 1;
const RIGHT: usize = 2;
const TOP: usize = 3;
const BOTTOM: usize = 4;
const LEADING: usize = 5;
const TRAILING: usize = 6;
const WIDTH: usize = 7;
const HEIGHT: usize = 8;
const CENTER_X: usize = 9;
const CENTER_Y: usize = 10;
const LAST_BASELINE: usize = 11;
const FIRST_BASELINE: usize = 12;
/// The space Apple leaves between things, and between them and what holds them.
const BETWEEN: f64 = 8.0;
const AROUND: f64 = 20.0;

// ---------------------------------------------------------------- NSLayoutConstraint

#[derive(Default, Clone)]
struct Constraint {
    first: Weak,
    second: Weak,
    attributes: [usize; 2],
    relation: isize,
    multiplier: f64,
    constant: f64,
    priority: f32,
    identifier: Held,
    archived: bool,
}
fn constraint<R>(o: Id, f: impl FnOnce(&mut Constraint) -> R) -> R {
    with::<Constraint, _>(o, f)
}
/// Those in effect, each retained.
static ACTIVE: Mutex<Vec<usize>> = Mutex::new(Vec::new());
fn active() -> Vec<usize> {
    ACTIVE.lock().unwrap().clone()
}
/// How often anything changed, and up to which of those each window was laid out: what one
/// window has seen says nothing of the others.
static CHANGES: AtomicU64 = AtomicU64::new(1);
static SEEN: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());
/// Every window is marked as one to be shown again, and none was looked at since.
static MARKED: AtomicBool = AtomicBool::new(false);
fn seen(win: usize) -> u64 {
    SEEN.lock().unwrap().iter().find(|s| s.0 == win).map_or(0, |s| s.1)
}
fn has_seen(win: usize, n: u64) {
    MARKED.store(false, SeqCst);
    let mut all = SEEN.lock().unwrap();
    match all.iter_mut().find(|s| s.0 == win) {
        Some(s) => s.1 = n,
        None => all.push((win, n)),
    }
    // A window's place may be another's later, which begins anew.
    if all.len() > 64 {
        let open = windows().lock().unwrap();
        all.retain(|s| open.contains_key(&s.0));
    }
}
/// Has every window laid out again before it is next shown.
pub(crate) fn changed() {
    CHANGES.fetch_add(1, SeqCst);
    if !MARKED.swap(true, SeqCst) {
        windows().lock().unwrap().values_mut().for_each(|w| w.dirty = true);
    }
}
/// For things that may matter to a layout, when there is one.
pub(crate) fn may_have_changed() {
    if in_use() {
        changed();
    }
}
fn in_use() -> bool {
    !ACTIVE.lock().unwrap().is_empty() || STACKS.load(SeqCst)
}

fn new_constraint(class: Id, first: Id, second: Id, attributes: [usize; 2], relation: isize, multiplier: f64, constant: f64) -> Id {
    make(class, Constraint { first: Weak::new(first), second: Weak::new(second), attributes, relation, multiplier, constant, priority: REQUIRED, ..Constraint::default() })
}
extern "C-unwind" fn co_make(class: Id, _: Sel, a: Id, aa: usize, relation: isize, b: Id, ba: usize, multiplier: f64, constant: f64) -> Id {
    new_constraint(class, a, b, [aa, ba], relation, multiplier, constant)
}
fn set_active(o: Id, on: bool) {
    let gone = {
        let mut all = ACTIVE.lock().unwrap();
        match (all.iter().position(|&c| c == o as usize), on) {
            (None, true) => {
                all.push(objc_retain(o) as usize);
                None
            }
            (Some(i), false) => Some(all.remove(i)),
            _ => return,
        }
    };
    changed();
    if let Some(c) = gone {
        // Whoever turns it off may still be using it.
        objc_autorelease(c as Id);
    }
}
extern "C-unwind" fn co_active(this: Id, _: Sel) -> bool {
    active().contains(&(this as usize))
}
extern "C-unwind" fn co_set_active(this: Id, _: Sel, on: bool) {
    set_active(this, on);
}
extern "C-unwind" fn co_activate(_: Id, _: Sel, all: Id) {
    nsarray_to_vec(all).unwrap_or_default().into_iter().for_each(|c| set_active(c, true));
}
extern "C-unwind" fn co_deactivate(_: Id, _: Sel, all: Id) {
    nsarray_to_vec(all).unwrap_or_default().into_iter().for_each(|c| set_active(c, false));
}
extern "C-unwind" fn co_constant(this: Id, _: Sel) -> f64 {
    constraint(this, |c| c.constant)
}
extern "C-unwind" fn co_set_constant(this: Id, _: Sel, v: f64) {
    if constraint(this, |c| std::mem::replace(&mut c.constant, v)) != v {
        may_have_changed();
    }
}
extern "C-unwind" fn co_priority(this: Id, _: Sel) -> f32 {
    constraint(this, |c| c.priority)
}
extern "C-unwind" fn co_set_priority(this: Id, _: Sel, v: f32) {
    constraint(this, |c| c.priority = v);
    may_have_changed();
}
extern "C-unwind" fn co_multiplier(this: Id, _: Sel) -> f64 {
    constraint(this, |c| c.multiplier)
}
extern "C-unwind" fn co_relation(this: Id, _: Sel) -> isize {
    constraint(this, |c| c.relation)
}
extern "C-unwind" fn co_first(this: Id, _: Sel) -> Id {
    constraint(this, |c| c.first.clone()).get()
}
extern "C-unwind" fn co_second(this: Id, _: Sel) -> Id {
    constraint(this, |c| c.second.clone()).get()
}
extern "C-unwind" fn co_first_attribute(this: Id, _: Sel) -> usize {
    constraint(this, |c| c.attributes[0])
}
extern "C-unwind" fn co_second_attribute(this: Id, _: Sel) -> usize {
    constraint(this, |c| c.attributes[1])
}
extern "C-unwind" fn co_first_anchor(this: Id, s: Sel) -> Id {
    anchor(co_first(this, s), co_first_attribute(this, s))
}
extern "C-unwind" fn co_second_anchor(this: Id, s: Sel) -> Id {
    let o = co_second(this, s);
    if o.is_null() { NIL } else { anchor(o, co_second_attribute(this, s)) }
}
extern "C-unwind" fn co_identifier(this: Id, _: Sel) -> Id {
    constraint(this, |c| c.identifier.clone()).get()
}
extern "C-unwind" fn co_set_identifier(this: Id, _: Sel, s: Id) {
    let s = Held::new(objc_autorelease(send(s, "copy", &[])));
    let _old = constraint(this, |c| std::mem::replace(&mut c.identifier, s));
}
extern "C-unwind" fn co_archived(this: Id, _: Sel) -> bool {
    constraint(this, |c| c.archived)
}
extern "C-unwind" fn co_set_archived(this: Id, _: Sel, v: bool) {
    constraint(this, |c| c.archived = v);
}
fn name_of(attribute: usize) -> &'static str {
    ["none", "left", "right", "top", "bottom", "leading", "trailing", "width", "height", "centerX", "centerY", "lastBaseline", "firstBaseline"].get(attribute).copied().unwrap_or("none")
}
/// `OBUNTU_MAC_TRACE_VIEWS`: lists every rule that is in use.
pub(crate) fn dump() {
    for c in active() {
        eprintln!("[rules] {}", describe(c as Id));
    }
}
fn describe(o: Id) -> String {
    let c = constraint(o, |c| c.clone());
    let name = |v: Id| if v.is_null() { "nil".to_owned() } else { format!("{}:{v:p}", obuntu_abi_foundation::payload::class_name_of(v)) };
    let sign = ["<=", "==", ">="][(c.relation + 1).clamp(0, 2) as usize];
    let right = if c.second.get().is_null() { String::new() } else { format!("{}.{} * {} + ", name(c.second.get()), name_of(c.attributes[1]), c.multiplier) };
    let id = string(c.identifier.get()).map_or(String::new(), |i| format!(" '{i}'"));
    format!("<NSLayoutConstraint:{o:p}{id} {}.{} {sign} {right}{} @{}>", name(c.first.get()), name_of(c.attributes[0]), c.constant, c.priority)
}
extern "C-unwind" fn co_description(this: Id, _: Sel) -> Id {
    text(&describe(this))
}

// ---------------------------------------------------------------- Visual format

/// Constraints written as a picture: `H:|-[a(>=80)]-12-[b(==a@750)]-|`.
struct Format<'a> {
    text: &'a str,
    metrics: Id,
    views: Id,
}
impl<'a> Format<'a> {
    fn eat(&mut self, s: &str) -> bool {
        match self.text.strip_prefix(s) {
            Some(r) => {
                self.text = r;
                true
            }
            None => false,
        }
    }
    fn until(&mut self, stops: &str) -> &'a str {
        let (a, b) = self.text.split_at(self.text.find(|c| stops.contains(c)).unwrap_or(self.text.len()));
        self.text = b;
        a.trim()
    }
    fn number(&self, t: &str) -> Option<f64> {
        t.parse().ok().or_else(|| {
            let n = send(self.metrics, "objectForKey:", &[text(t) as usize]);
            (!n.is_null()).then(|| string(send(n, "stringValue", &[]))?.parse().ok()).flatten()
        })
    }
    /// `(>=20@500,<=40)`, or one bare number: how, how much (a number or a view), how much wanted.
    fn sizes(&mut self) -> Option<Vec<(isize, Result<f64, Id>, f32)>> {
        let list = if self.eat("(") {
            let l = self.until(")");
            self.eat(")").then_some(l)?
        } else {
            self.until("-[|")
        };
        list.split(',').map(|p| {
            let p = p.trim();
            let (relation, p) = p.strip_prefix(">=").map(|p| (1, p)).or(p.strip_prefix("<=").map(|p| (-1, p))).or(p.strip_prefix("==").map(|p| (0, p))).unwrap_or((0, p));
            let (what, priority) = p.split_once('@').map_or((p, REQUIRED), |(w, q)| (w, self.number(q.trim()).unwrap_or(1000.0) as f32));
            let what = what.trim();
            let v = self.number(what).map(Ok).or_else(|| Some(send(self.views, "objectForKey:", &[text(what) as usize])).filter(|v| !v.is_null()).map(Err))?;
            Some((relation, v, priority))
        }).collect()
    }
    fn read(mut self, options: usize) -> Option<Vec<Id>> {
        let class = class("NSLayoutConstraint");
        let vertical = self.eat("V:");
        self.eat("H:");
        let (start, end, size) = if vertical { (TOP, BOTTOM, HEIGHT) } else if options & 0x1_0000 != 0 { (LEFT, RIGHT, WIDTH) } else { (LEADING, TRAILING, WIDTH) };
        let mut out = Vec::new();
        let mut row = Vec::new();
        let add = |out: &mut Vec<Id>, c: Id, p: f32| {
            constraint(c, |c| c.priority = p);
            out.push(c);
        };
        // What came before: a view and its far edge, or the superview, known once a view is.
        let mut before: Option<(Id, usize)> = None;
        let mut edge = self.eat("|");
        loop {
            let mut gap = vec![(0, Ok(0.0), REQUIRED)];
            if self.eat("-") {
                gap = if self.text.starts_with(['[', '|']) { vec![(0, Ok(f64::NAN), REQUIRED)] } else { self.sizes()? };
                self.eat("-");
            }
            let standard = |v: f64, around: bool| if v.is_nan() { if around { AROUND } else { BETWEEN } } else { v };
            if self.eat("|") {
                let (v, far) = before?;
                for (relation, space, p) in gap {
                    add(&mut out, new_constraint(class, send(v, "superview", &[]), v, [end, far], relation, 1.0, standard(space.ok()?, true)), p);
                }
                break;
            }
            if !self.eat("[") {
                break;
            }
            let name = self.until("(]");
            let v = send(self.views, "objectForKey:", &[text(name) as usize]);
            if v.is_null() {
                return None;
            }
            if self.text.starts_with('(') {
                for (relation, s, p) in self.sizes()? {
                    let c = match s {
                        Ok(n) => new_constraint(class, v, NIL, [size, 0], relation, 1.0, n),
                        Err(other) => new_constraint(class, v, other, [size, size], relation, 1.0, 0.0),
                    };
                    add(&mut out, c, p);
                }
            }
            self.eat("]").then_some(())?;
            let from = match before {
                Some(b) => Some((b, false)),
                None if edge => Some(((send(v, "superview", &[]), start), true)),
                None => None,
            };
            if let Some(((other, side), around)) = from {
                for (relation, space, p) in gap {
                    add(&mut out, new_constraint(class, v, other, [start, side], relation, 1.0, standard(space.ok()?, around)), p);
                }
            }
            edge = false;
            before = Some((v, end));
            row.push(v);
        }
        // Options line the views up with each other.
        for a in (1..=LAST_BASELINE).filter(|a| options & 1 << a != 0) {
            row.windows(2).for_each(|w| add(&mut out, new_constraint(class, w[0], w[1], [a, a], 0, 1.0, 0.0), REQUIRED));
        }
        self.text.trim().is_empty().then_some(out)
    }
}
extern "C-unwind" fn co_visual(_: Id, _: Sel, format: Id, options: usize, metrics: Id, views: Id) -> Id {
    let t = string(format).unwrap_or_default();
    let read = Format { text: &t.replace(' ', ""), metrics, views }.read(options);
    match read {
        Some(all) => array(all),
        None => {
            obuntu_abi_foundation::extras::raise("NSInvalidArgumentException", &format!("Unable to parse constraint format: {t}; the views are {}", string(send(views, "description", &[])).unwrap_or_else(|| "nil".into())));
            NIL
        }
    }
}

// ---------------------------------------------------------------- Anchors

#[derive(Default, Clone)]
struct Anchor {
    item: Weak,
    attribute: usize,
}
fn anchor(item: Id, attribute: usize) -> Id {
    let name = match attribute {
        WIDTH | HEIGHT => "NSLayoutDimension",
        TOP | BOTTOM | CENTER_Y | LAST_BASELINE | FIRST_BASELINE => "NSLayoutYAxisAnchor",
        _ => "NSLayoutXAxisAnchor",
    };
    make(class(name), Anchor { item: Weak::new(item), attribute })
}
fn read_anchor(o: Id) -> (Id, usize) {
    let a = with::<Anchor, _>(o, |a| a.clone());
    (a.item.get(), a.attribute)
}
fn related(a: Id, b: Id, relation: isize, multiplier: f64, constant: f64) -> Id {
    let ((i, ia), (j, ja)) = (read_anchor(a), if b.is_null() { (NIL, 0) } else { read_anchor(b) });
    new_constraint(class("NSLayoutConstraint"), i, j, [ia, ja], relation, multiplier, constant)
}
extern "C-unwind" fn an_to<const R: isize>(this: Id, _: Sel, other: Id) -> Id {
    related(this, other, R, 1.0, 0.0)
}
extern "C-unwind" fn an_to_plus<const R: isize>(this: Id, _: Sel, other: Id, c: f64) -> Id {
    related(this, other, R, 1.0, c)
}
extern "C-unwind" fn an_constant<const R: isize>(this: Id, _: Sel, c: f64) -> Id {
    related(this, NIL, R, 1.0, c)
}
extern "C-unwind" fn an_times<const R: isize>(this: Id, _: Sel, other: Id, m: f64) -> Id {
    related(this, other, R, m, 0.0)
}
extern "C-unwind" fn an_times_plus<const R: isize>(this: Id, _: Sel, other: Id, m: f64, c: f64) -> Id {
    related(this, other, R, m, c)
}
/// The standard space: more to something this is inside of.
extern "C-unwind" fn an_spaced<const R: isize>(this: Id, _: Sel, other: Id, m: f64) -> Id {
    let ((a, _), (b, _)) = (read_anchor(this), read_anchor(other));
    let inside = |x: Id, y: Id| owner(x) == owner(y) || view(owner(x)).is_some_and(|v| v.superview == owner(y) as usize);
    let space = if inside(a, b) || inside(b, a) { AROUND } else { BETWEEN };
    related(this, other, R, 1.0, m * space)
}
extern "C-unwind" fn an_item(this: Id, _: Sel) -> Id {
    read_anchor(this).0
}
extern "C-unwind" fn an_name(this: Id, _: Sel) -> Id {
    text(name_of(read_anchor(this).1))
}
macro_rules! anchors {
    ($($name:ident $selector:literal $attribute:expr;)*) => {
        $(extern "C-unwind" fn $name(this: Id, _: Sel) -> Id {
            anchor(this, $attribute)
        })*
        const ANCHORS: [(&str, extern "C-unwind" fn(Id, Sel) -> Id); 12] = [$(($selector, $name)),*];
    };
}
anchors! {
    v_leading "leadingAnchor" LEADING;
    v_trailing "trailingAnchor" TRAILING;
    v_left "leftAnchor" LEFT;
    v_right "rightAnchor" RIGHT;
    v_top "topAnchor" TOP;
    v_bottom "bottomAnchor" BOTTOM;
    v_width "widthAnchor" WIDTH;
    v_height "heightAnchor" HEIGHT;
    v_center_x "centerXAnchor" CENTER_X;
    v_center_y "centerYAnchor" CENTER_Y;
    v_first "firstBaselineAnchor" FIRST_BASELINE;
    v_last "lastBaselineAnchor" LAST_BASELINE;
}

// ---------------------------------------------------------------- NSLayoutGuide

#[derive(Default, Clone)]
struct Guide {
    owner: Weak,
    identifier: Held,
    frame: CGRect,
    /// How far inside its view a view's own guide is; a guide an app adds goes where it is told.
    inset: Option<f64>,
}
fn guide<R>(o: Id, f: impl FnOnce(&mut Guide) -> R) -> R {
    with::<Guide, _>(o, f)
}
/// The view an item is, or belongs to.
fn owner(item: Id) -> Id {
    if is_a(item, "NSLayoutGuide") { guide(item, |g| g.owner.clone()).get() } else { item }
}
extern "C-unwind" fn gu_owner(this: Id, _: Sel) -> Id {
    owner(this)
}
extern "C-unwind" fn gu_set_owner(this: Id, _: Sel, v: Id) {
    guide(this, |g| g.owner = Weak::new(v));
}
extern "C-unwind" fn gu_identifier(this: Id, _: Sel) -> Id {
    guide(this, |g| g.identifier.clone()).get()
}
extern "C-unwind" fn gu_set_identifier(this: Id, _: Sel, s: Id) {
    let s = Held::new(objc_autorelease(send(s, "copy", &[])));
    let _old = guide(this, |g| std::mem::replace(&mut g.identifier, s));
}
extern "C-unwind" fn gu_frame(this: Id, _: Sel) -> CGRect {
    guide(this, |g| g.frame)
}
/// Guides by view, each retained: an app's, and the view's own by name.
static GUIDES: Mutex<Vec<(usize, &'static str, usize)>> = Mutex::new(Vec::new());
fn own_guide(v: Id, name: &'static str, inset: f64) -> Id {
    if let Some(g) = GUIDES.lock().unwrap().iter().find(|g| g.0 == v as usize && g.1 == name) {
        return g.2 as Id;
    }
    let g = make(class("NSLayoutGuide"), Guide { owner: Weak::new(v), inset: Some(inset), ..Guide::default() });
    GUIDES.lock().unwrap().push((v as usize, name, objc_retain(g) as usize));
    g
}
extern "C-unwind" fn v_safe_guide(this: Id, _: Sel) -> Id {
    own_guide(this, "safe area", 0.0)
}
extern "C-unwind" fn v_margins_guide(this: Id, _: Sel) -> Id {
    own_guide(this, "margins", BETWEEN)
}
extern "C-unwind" fn w_content_guide(this: Id, _: Sel) -> Id {
    own_guide(send(this, "contentView", &[]), "content", 0.0)
}
extern "C-unwind" fn v_add_guide(this: Id, _: Sel, g: Id) {
    guide(g, |g| g.owner = Weak::new(this));
    GUIDES.lock().unwrap().push((this as usize, "", objc_retain(g) as usize));
}
extern "C-unwind" fn v_remove_guide(this: Id, _: Sel, g: Id) {
    let gone = {
        let mut all = GUIDES.lock().unwrap();
        all.iter().position(|x| x.0 == this as usize && x.2 == g as usize).map(|i| all.remove(i))
    };
    if gone.is_some() {
        for c in active().into_iter().filter(|&c| items(c as Id).contains(&(g as usize))) {
            set_active(c as Id, false);
        }
        objc_autorelease(g);
    }
}
extern "C-unwind" fn v_guides(this: Id, _: Sel) -> Id {
    array(GUIDES.lock().unwrap().iter().filter(|g| g.0 == this as usize && g.1.is_empty()).map(|g| g.2 as Id).collect())
}

#[path = "grid.rs"]
mod grid;

// ---------------------------------------------------------------- NSStackView

/// Whether there is any.
static STACKS: AtomicBool = AtomicBool::new(false);
#[derive(Clone)]
struct Stack {
    /// The views in order, each with its gravity: before, middle, after.
    views: Vec<(Weak, usize)>,
    vertical: bool,
    alignment: usize,
    spacing: f64,
    distribution: isize,
    insets: [f64; 4],
    after: Vec<(usize, f64)>,
    detaches: bool,
    hugging: [f32; 2],
    clipping: [f32; 2],
    delegate: Weak,
}
impl Default for Stack {
    fn default() -> Stack {
        Stack {
            views: Vec::new(),
            vertical: false,
            alignment: CENTER_Y,
            spacing: BETWEEN,
            distribution: GRAVITY,
            insets: [0.0; 4],
            after: Vec::new(),
            detaches: true,
            hugging: [LOOSE; 2],
            clipping: [REQUIRED; 2],
            delegate: Weak::default(),
        }
    }
}
/// How much a stack holds on to what is in it, a little less than views do to their size.
const LOOSE: f32 = 249.99998;
const GRAVITY: isize = -1;
const FILL: isize = 0;
const FILL_EQUALLY: isize = 1;
const FILL_PROPORTIONALLY: isize = 2;
const EQUAL_SPACING: isize = 3;
const EQUAL_CENTERING: isize = 4;
const BEFORE: usize = 1;
const MIDDLE: usize = 2;
const DEFAULT_SPACING: f64 = f32::MAX as f64;

fn stack<R>(o: Id, f: impl FnOnce(&mut Stack) -> R) -> R {
    // Views keep their own state, so this sits beside it.
    with::<Stack, _>(props::companion::<Stack>(o, "stack"), f)
}
fn restack<R>(o: Id, f: impl FnOnce(&mut Stack) -> R) -> R {
    let r = stack(o, f);
    changed();
    r
}
fn insert(this: Id, v: Id, at: usize, gravity: usize) {
    if v.is_null() {
        return;
    }
    STACKS.store(true, SeqCst);
    props::store(v, TRANSLATES, Kind::Int, 0);
    let weak = Weak::new(v);
    restack(this, |s| {
        s.views.retain(|x| x.0.get() != v);
        let at = at.min(s.views.len());
        s.views.insert(at, (weak, gravity));
    });
    if view(v).is_none_or(|x| x.superview != this as usize) {
        send(this, "addSubview:", &[v as usize]);
    }
}
extern "C-unwind" fn st_with_views(class: Id, _: Sel, views: Id) -> Id {
    let s = objc_autorelease(send(send(class, "alloc", &[]), "init", &[]));
    props::store(s, TRANSLATES, Kind::Int, 0);
    stack(s, |s| s.distribution = FILL);
    nsarray_to_vec(views).unwrap_or_default().into_iter().for_each(|v| insert(s, v, usize::MAX, BEFORE));
    s
}
extern "C-unwind" fn st_add(this: Id, _: Sel, v: Id) {
    insert(this, v, usize::MAX, BEFORE);
}
extern "C-unwind" fn st_insert(this: Id, _: Sel, v: Id, at: isize) {
    insert(this, v, at.max(0) as usize, BEFORE);
}
extern "C-unwind" fn st_remove(this: Id, _: Sel, v: Id) {
    restack(this, |s| s.views.retain(|x| x.0.get() != v));
}
extern "C-unwind" fn st_remove_view(this: Id, s: Sel, v: Id) {
    st_remove(this, s, v);
    send(v, "removeFromSuperview", &[]);
}
extern "C-unwind" fn st_views(this: Id, _: Sel) -> Id {
    array(stack(this, |s| s.views.clone()).iter().map(|v| v.0.get()).filter(|v| !v.is_null()).collect())
}
extern "C-unwind" fn st_add_in(this: Id, _: Sel, v: Id, gravity: usize) {
    let at = stack(this, |s| s.views.iter().rposition(|x| x.1 <= gravity).map_or(0, |i| i + 1));
    insert(this, v, at, gravity);
}
extern "C-unwind" fn st_insert_in(this: Id, _: Sel, v: Id, i: usize, gravity: usize) {
    let first = stack(this, |s| s.views.iter().position(|x| x.1 >= gravity).unwrap_or(s.views.len()));
    insert(this, v, first + i, gravity);
}
extern "C-unwind" fn st_views_in(this: Id, _: Sel, gravity: usize) -> Id {
    array(stack(this, |s| s.views.clone()).iter().filter(|v| v.1 == gravity).map(|v| v.0.get()).filter(|v| !v.is_null()).collect())
}
extern "C-unwind" fn st_set_views_in(this: Id, s: Sel, views: Id, gravity: usize) {
    for v in nsarray_to_vec(st_views_in(this, s, gravity)).unwrap_or_default() {
        st_remove_view(this, s, v);
    }
    nsarray_to_vec(views).unwrap_or_default().into_iter().for_each(|v| st_add_in(this, s, v, gravity));
}
extern "C-unwind" fn st_orientation(this: Id, _: Sel) -> isize {
    stack(this, |s| s.vertical as isize)
}
extern "C-unwind" fn st_set_orientation(this: Id, _: Sel, v: isize) {
    restack(this, |s| {
        let vertical = v == 1;
        // The other way round, being centred is about the other axis.
        s.alignment = match s.alignment {
            CENTER_Y if vertical => CENTER_X,
            CENTER_X if !vertical => CENTER_Y,
            a => a,
        };
        s.vertical = vertical;
    });
}
extern "C-unwind" fn st_alignment(this: Id, _: Sel) -> usize {
    stack(this, |s| s.alignment)
}
extern "C-unwind" fn st_set_alignment(this: Id, _: Sel, v: usize) {
    restack(this, |s| s.alignment = v);
}
extern "C-unwind" fn st_spacing(this: Id, _: Sel) -> f64 {
    stack(this, |s| s.spacing)
}
extern "C-unwind" fn st_set_spacing(this: Id, _: Sel, v: f64) {
    restack(this, |s| s.spacing = v);
}
extern "C-unwind" fn st_distribution(this: Id, _: Sel) -> isize {
    stack(this, |s| s.distribution)
}
extern "C-unwind" fn st_set_distribution(this: Id, _: Sel, v: isize) {
    restack(this, |s| s.distribution = v);
}
/// `NSEdgeInsets`: top, left, bottom, right.
#[repr(C)]
#[derive(Clone, Copy)]
struct Insets([f64; 4]);
extern "C-unwind" fn st_insets(this: Id, _: Sel) -> Insets {
    Insets(stack(this, |s| s.insets))
}
extern "C-unwind" fn st_set_insets(this: Id, _: Sel, v: Insets) {
    restack(this, |s| s.insets = v.0);
}
extern "C-unwind" fn st_detaches(this: Id, _: Sel) -> bool {
    stack(this, |s| s.detaches)
}
extern "C-unwind" fn st_set_detaches(this: Id, _: Sel, v: bool) {
    restack(this, |s| s.detaches = v);
}
extern "C-unwind" fn st_set_after(this: Id, _: Sel, space: f64, v: Id) {
    restack(this, |s| {
        s.after.retain(|a| a.0 != v as usize);
        if space != DEFAULT_SPACING {
            s.after.push((v as usize, space));
        }
    });
}
extern "C-unwind" fn st_after(this: Id, _: Sel, v: Id) -> f64 {
    stack(this, |s| s.after.iter().find(|a| a.0 == v as usize).map_or(DEFAULT_SPACING, |a| a.1))
}
extern "C-unwind" fn st_set_hugging(this: Id, _: Sel, p: f32, axis: usize) {
    restack(this, |s| s.hugging[axis.min(1)] = p);
}
extern "C-unwind" fn st_hugging(this: Id, _: Sel, axis: usize) -> f32 {
    stack(this, |s| s.hugging[axis.min(1)])
}
extern "C-unwind" fn st_set_clipping(this: Id, _: Sel, p: f32, axis: usize) {
    restack(this, |s| s.clipping[axis.min(1)] = p);
}
extern "C-unwind" fn st_clipping(this: Id, _: Sel, axis: usize) -> f32 {
    stack(this, |s| s.clipping[axis.min(1)])
}
extern "C-unwind" fn st_delegate(this: Id, _: Sel) -> Id {
    stack(this, |s| s.delegate.clone()).get()
}
extern "C-unwind" fn st_set_delegate(this: Id, _: Sel, d: Id) {
    let d = Weak::new(d);
    stack(this, |s| s.delegate = d);
}

// ---------------------------------------------------------------- NSView

const TRANSLATES: &str = "translatesAutoresizingMaskIntoConstraints";
/// Whether a view's frame is what it was given, rather than worked out.
pub(crate) fn keeps_its_frame(v: Id) -> bool {
    send(v, TRANSLATES, &[]) as usize & 0xff != 0
}
extern "C-unwind" fn v_set_translates(this: Id, _: Sel, on: bool) {
    props::store(this, TRANSLATES, Kind::Int, on as u64);
    may_have_changed();
}
extern "C-unwind" fn v_translates(this: Id, _: Sel) -> bool {
    // Until it is said, a frame is a frame.
    props::load_or(this, TRANSLATES, 1) != 0
}
extern "C-unwind" fn v_no_size(_: Id, _: Sel) -> CGSize {
    CGSize { width: -1.0, height: -1.0 }
}
extern "C-unwind" fn v_edges(this: Id, _: Sel) -> Insets {
    Insets(crate::controls::outside(this))
}
/// What a view's frame has outside of its alignment rectangle, which constraints are about:
/// top, left, bottom and right.
fn outside(v: Id) -> [f64; 4] {
    let sel = intern_sel("alignmentRectInsets");
    let f = class_getMethodImplementation(object_getClass(v), sel) as usize;
    if f == v_edges as *const () as usize || f == 0 { crate::controls::outside(v) } else { call_c_for_four(f, &[v as u64, sel as u64]) }
}
/// A rectangle larger by those, or smaller if `by` is -1; `y` is where its foot is unless
/// the superview counts down.
fn grown(v: Id, r: CGRect, by: f64) -> CGRect {
    let [t, l, b, right] = outside(v).map(|n| n * by);
    let up = view(v).map_or(0, |v| v.superview);
    let y = if up != 0 && view_is_flipped(up) { t } else { b };
    CGRect::new(r.origin.x - l, r.origin.y - y, r.size.width + l + right, r.size.height + t + b)
}
extern "C-unwind" fn v_alignment_rect(this: Id, _: Sel, r: CGRect) -> CGRect {
    grown(this, r, -1.0)
}
extern "C-unwind" fn v_frame_for(this: Id, _: Sel, r: CGRect) -> CGRect {
    grown(this, r, 1.0)
}
extern "C-unwind" fn v_size_changed(_: Id, _: Sel) {
    may_have_changed();
}
const HUGGING: [&str; 2] = ["_hugging.h", "_hugging.v"];
const RESISTING: [&str; 2] = ["_resisting.h", "_resisting.v"];
fn wish(v: Id, keys: [&'static str; 2], axis: usize) -> f32 {
    let usual = if keys == RESISTING {
        750.0
    } else if axis == 1 && (is_a(v, "NSControl") || is_a(v, "NSStackView") || is_a(v, "NSGridView")) {
        // Controls are as tall as they are.
        750.0
    } else {
        250.0
    };
    f64::from_bits(props::load_or(v, keys[axis.min(1)], f64::to_bits(usual))) as f32
}
extern "C-unwind" fn v_hugging(this: Id, _: Sel, axis: usize) -> f32 {
    wish(this, HUGGING, axis)
}
extern "C-unwind" fn v_set_hugging(this: Id, _: Sel, p: f32, axis: usize) {
    props::store(this, HUGGING[axis.min(1)], Kind::Real, (p as f64).to_bits());
    may_have_changed();
}
extern "C-unwind" fn v_resisting(this: Id, _: Sel, axis: usize) -> f32 {
    wish(this, RESISTING, axis)
}
pub(crate) fn set_resisting(v: Id, axis: usize, p: f32) {
    props::store(v, RESISTING[axis], Kind::Real, (p as f64).to_bits());
}
extern "C-unwind" fn v_set_resisting(this: Id, _: Sel, p: f32, axis: usize) {
    props::store(this, RESISTING[axis.min(1)], Kind::Real, (p as f64).to_bits());
    may_have_changed();
}
/// The views a constraint is about, or whose guides it is about.
fn items(c: Id) -> [usize; 2] {
    let (a, b) = constraint(c, |c| (c.first.clone(), c.second.clone()));
    [a.get() as usize, b.get() as usize]
}
fn above(mut v: usize) -> Vec<usize> {
    let st = store().lock().unwrap();
    let mut out = Vec::new();
    while v != 0 {
        out.push(v);
        v = st.views.get(&v).map_or(0, |s| s.superview);
    }
    out
}
/// The nearest view that has both of a constraint's in it: the one that holds it.
fn holder(c: Id) -> usize {
    let [a, b] = items(c).map(|i| owner(i as Id) as usize);
    if b == 0 {
        return a;
    }
    let over = above(b);
    above(a).into_iter().find(|v| over.contains(v)).unwrap_or(0)
}
extern "C-unwind" fn v_constraints(this: Id, _: Sel) -> Id {
    array(active().into_iter().filter(|&c| holder(c as Id) == this as usize).map(|c| c as Id).collect())
}
extern "C-unwind" fn v_add_constraint(_: Id, _: Sel, c: Id) {
    set_active(c, true);
}
extern "C-unwind" fn v_remove_constraint(_: Id, _: Sel, c: Id) {
    set_active(c, false);
}
/// A view that is taken away takes with it what tied it to those that stay.
pub(crate) fn detach(v: usize) {
    if !in_use() {
        return;
    }
    for c in active() {
        let inside = items(c as Id).map(|i| i != 0 && above(owner(i as Id) as usize).contains(&v));
        let tied = items(c as Id).map(|i| i != 0);
        if tied[1] && inside[0] != inside[1] {
            set_active(c as Id, false);
        }
    }
    changed();
}
extern "C-unwind" fn v_fitting(this: Id, _: Sel) -> CGSize {
    let frames = solve(this as usize, Size::Least);
    let own = size_of(this);
    let known = |a: f64, b: f64| if a > 0.0 { a } else { b.max(0.0) };
    frames.get(&(this as usize)).map_or(CGSize { width: own.0.max(0.0), height: own.1.max(0.0) }, |r| CGSize { width: known(r.size.width, own.0), height: known(r.size.height, own.1) })
}
extern "C-unwind" fn v_layout_subtree(this: Id, _: Sel) {
    let root = above(this as usize).last().copied().unwrap_or(0);
    if !crate::animation::is_implicit() {
        return lay_out(root);
    }
    let all = crate::views::collect_view_subtree(root);
    let before = all.into_iter().filter_map(|v| view(v as Id).map(|s| (v, s.frame))).collect();
    lay_out(root);
    crate::animation::from_frames(before);
}
extern "C-unwind" fn w_layout(this: Id, _: Sel) {
    lay_out_window(this as usize);
}
extern "C-unwind" fn v_needs_layout(this: Id, _: Sel) -> bool {
    WAITING.lock().unwrap().contains(&(this as usize))
}
extern "C-unwind" fn v_set_needs_layout(this: Id, _: Sel, on: bool) {
    let mut w = WAITING.lock().unwrap();
    if on { w.insert(this as usize) } else { w.remove(&(this as usize)) };
    drop(w);
    if on {
        crate::views::mark_window_of_view_dirty(this as usize);
    }
}
/// Views to be sent `layout`, and `updateConstraints`.
static WAITING: Mutex<std::collections::BTreeSet<usize>> = Mutex::new(std::collections::BTreeSet::new());
static UPDATING: Mutex<std::collections::BTreeSet<usize>> = Mutex::new(std::collections::BTreeSet::new());
extern "C-unwind" fn v_needs_update(this: Id, _: Sel) -> bool {
    UPDATING.lock().unwrap().contains(&(this as usize))
}
extern "C-unwind" fn v_set_needs_update(this: Id, _: Sel, on: bool) {
    let mut w = UPDATING.lock().unwrap();
    if on { w.insert(this as usize) } else { w.remove(&(this as usize)) };
    drop(w);
    if on {
        changed();
    }
}
extern "C-unwind" fn v_update(_: Id, _: Sel) {}
extern "C-unwind" fn v_update_subtree(this: Id, _: Sel) {
    update_constraints(this as usize);
}
fn update_constraints(root: usize) {
    // Apps add constraints here; those deepest go first.
    for v in crate::views::collect_view_subtree(root).into_iter().rev() {
        if UPDATING.lock().unwrap().remove(&v) {
            send(v as Id, "updateConstraints", &[]);
        }
    }
}
/// A view that arrives is asked for its constraints once, if it makes any.
pub(crate) fn arrived(v: usize) {
    let sel = intern_sel("updateConstraints");
    let own = |v: usize| class_getMethodImplementation(object_getClass(v as Id), sel) as usize != v_update as *const () as usize;
    let some: Vec<usize> = crate::views::collect_view_subtree(v).into_iter().filter(|&v| own(v)).collect();
    if !some.is_empty() {
        UPDATING.lock().unwrap().extend(some);
        changed();
    }
    may_have_changed();
}

pub(crate) fn size_of(v: Id) -> (f64, f64) {
    let sel = intern_sel("intrinsicContentSize");
    let f = class_getMethodImplementation(object_getClass(v), sel) as usize;
    if f == 0 { (-1.0, -1.0) } else { call_c_for_pair(f, &[v as u64, sel as u64], &[]) }
}

// ---------------------------------------------------------------- Layout

/// Edges of an item, as numbers of unknowns: left, top, width, height.
fn unknown(item: usize, which: usize) -> usize {
    // Items are at even addresses at least eight apart.
    item + which
}
type Terms = Vec<(usize, f64)>;
/// An attribute of an item, and what is to be added to it.
fn attribute(item: usize, a: usize) -> (Terms, f64) {
    let (l, t, w, h) = (unknown(item, 0), unknown(item, 1), unknown(item, 2), unknown(item, 3));
    match a {
        LEFT | LEADING => (vec![(l, 1.0)], 0.0),
        RIGHT | TRAILING => (vec![(l, 1.0), (w, 1.0)], 0.0),
        TOP => (vec![(t, 1.0)], 0.0),
        BOTTOM => (vec![(t, 1.0), (h, 1.0)], 0.0),
        WIDTH => (vec![(w, 1.0)], 0.0),
        HEIGHT => (vec![(h, 1.0)], 0.0),
        CENTER_X => (vec![(l, 1.0), (w, 0.5)], 0.0),
        CENTER_Y => (vec![(t, 1.0), (h, 0.5)], 0.0),
        LAST_BASELINE => (vec![(t, 1.0), (h, 1.0)], -crate::controls::baselines(item as Id).1),
        FIRST_BASELINE => (vec![(t, 1.0)], crate::controls::baselines(item as Id).0),
        _ => (Vec::new(), 0.0),
    }
}
/// `left  relation  right * times + constant`.
fn equation(left: (Terms, f64), relation: Relation, right: (Terms, f64), times: f64, constant: f64, priority: f32) -> Equation {
    let mut terms = left.0;
    terms.extend(right.0.into_iter().map(|(v, c)| (v, -c * times)));
    Equation { terms, constant: left.1 - right.1 * times - constant, relation, priority }
}
const NOTHING: (Terms, f64) = (Vec::new(), 0.0);

#[derive(Clone, Copy)]
enum Size {
    /// A window's, which gives way to what has to fit in it.
    Window(f64, f64),
    /// As it is.
    Own,
    /// As small as what is in it allows.
    Least,
}
/// How much a window's size counts for (`NSLayoutPriorityWindowSizeStayPut`), and being small
/// when that is what is asked (`NSLayoutPriorityFittingSizeCompression`).
const STAY_PUT: f32 = 500.0;
/// A stack lines up what is in it, unless constraints of the app's say otherwise or text
/// would be cut off for it.
const LINED_UP: f32 = 740.0;
const SMALL: f32 = 50.0;

/// Where everything under `root` that takes part in layout goes, from its top left corner.
fn solve(root: usize, size: Size) -> HashMap<usize, CGRect> {
    let tree = crate::views::collect_view_subtree(root);
    let known: HashSet<usize> = tree.iter().copied().collect();
    let live: Vec<(usize, Constraint)> = active()
        .into_iter()
        .map(|c| (c, constraint(c as Id, |c| c.clone())))
        .filter(|(_, c)| {
            let (a, b) = (c.first.get(), c.second.get());
            known.contains(&(owner(a) as usize)) && (b.is_null() && c.attributes[1] == 0 || known.contains(&(owner(b) as usize)))
        })
        .collect();
    let stacks: Vec<usize> = if STACKS.load(SeqCst) { tree.iter().copied().filter(|&v| is_a(v as Id, "NSStackView")).collect() } else { Vec::new() };
    let grids: Vec<usize> = if grid::GRIDS.load(SeqCst) { tree.iter().copied().filter(|&v| is_a(v as Id, "NSGridView")).collect() } else { Vec::new() };
    // Views that nothing is said about, nor about anything in them, stay out of it.
    let mut involved: HashSet<usize> = HashSet::new();
    let mut guides: HashSet<usize> = HashSet::new();
    let mut involve = |v: usize| involved.extend(above(v));
    for (_, c) in &live {
        for i in [c.first.get(), c.second.get()].into_iter().filter(|i| !i.is_null()) {
            involve(owner(i) as usize);
            if owner(i) != i {
                guides.insert(i as usize);
            }
        }
    }
    for &s in &stacks {
        involve(s);
        stack(s as Id, |s| s.views.clone()).iter().map(|v| v.0.get()).filter(|v| !v.is_null()).for_each(|v| involve(v as usize));
    }
    for &g in &grids {
        involve(g);
        grid::contents(g).into_iter().for_each(&mut involve);
    }
    if involved.is_empty() {
        return HashMap::new();
    }
    let mut own_sizes: HashMap<usize, (f64, f64)> = HashMap::new();
    let mut frames = HashMap::new();
    // Text that wraps is as tall as its width makes it, which is known only afterwards.
    for round in 0..3 {
        let mut s = Solver::default();
        let mut add = |e: Equation, from: Option<usize>| {
            if !s.add(&e) && round == 0 {
                if let Some(c) = from {
                    eprintln!("[AppKit] Unable to simultaneously satisfy constraints. Will attempt to recover by breaking constraint {}", describe(c as Id));
                }
            }
        };
        let fixed = |v: usize, n: f64, p: f32| Equation { terms: vec![(v, 1.0)], constant: -n, relation: Relation::Equal, priority: p };
        let frame = view(root as Id).map_or(CGRect::default(), |v| v.frame);
        add(fixed(unknown(root, 0), 0.0, REQUIRED), None);
        add(fixed(unknown(root, 1), 0.0, REQUIRED), None);
        let (w, h, p) = match size {
            Size::Window(w, h) => (w, h, STAY_PUT),
            Size::Own => (frame.size.width, frame.size.height, REQUIRED),
            Size::Least => (0.0, 0.0, SMALL),
        };
        add(fixed(unknown(root, 2), w, p), None);
        add(fixed(unknown(root, 3), h, p), None);
        for &v in tree.iter().filter(|v| involved.contains(v)) {
            for which in [2, 3] {
                add(Equation { terms: vec![(unknown(v, which), 1.0)], constant: 0.0, relation: Relation::GreaterOrEqual, priority: REQUIRED }, None);
            }
            if v != root && keeps_its_frame(v as Id) {
                stay(v, &mut |e| add(e, None));
            }
        }
        for (c, k) in &live {
            let (a, b) = (k.first.get() as usize, k.second.get() as usize);
            let relation = [Relation::LessOrEqual, Relation::Equal, Relation::GreaterOrEqual][(k.relation + 1).clamp(0, 2) as usize];
            let right = if b == 0 { NOTHING } else { attribute(b, k.attributes[1]) };
            add(equation(attribute(a, k.attributes[0]), relation, right, if b == 0 { 1.0 } else { k.multiplier }, k.constant, k.priority), Some(*c));
        }
        for &g in &guides {
            if let Some(inset) = guide(g as Id, |g| g.inset) {
                let v = owner(g as Id) as usize;
                // Room that nothing is over: a toolbar may lie over the top.
                let over = if inset == 0.0 { crate::toolbar::covers(v) } else { 0.0 };
                for (a, by) in [(LEFT, inset), (TOP, inset + over), (RIGHT, -inset), (BOTTOM, -inset)] {
                    add(equation(attribute(g, a), Relation::Equal, attribute(v, a), 1.0, by, REQUIRED), None);
                }
            }
        }
        for &v in &stacks {
            arrange(v, &mut |e| add(e, None));
        }
        for &g in &grids {
            grid::arrange(g, &mut |e| add(e, None));
        }
        for &v in tree.iter().filter(|&&v| involved.contains(&v) && (v == root || !keeps_its_frame(v as Id))) {
            let size = *own_sizes.entry(v).or_insert_with(|| size_of(v as Id));
            for (axis, n) in [size.0, size.1].into_iter().enumerate().filter(|(_, n)| *n >= 0.0) {
                let edge = unknown(v, 2 + axis);
                add(Equation { terms: vec![(edge, 1.0)], constant: -n, relation: Relation::LessOrEqual, priority: wish(v as Id, HUGGING, axis) }, None);
                add(Equation { terms: vec![(edge, 1.0)], constant: -n, relation: Relation::GreaterOrEqual, priority: wish(v as Id, RESISTING, axis) }, None);
            }
        }
        let value = s.solve();
        frames = involved
            .iter()
            .chain(&guides)
            .filter(|v| known.contains(v) || guides.contains(v))
            .map(|&v| (v, CGRect::new(value(unknown(v, 0)), value(unknown(v, 1)), value(unknown(v, 2)), value(unknown(v, 3)))))
            .collect();
        let mut again = false;
        for (v, old) in own_sizes.iter_mut() {
            let width = frames.get(v).map_or(0.0, |r: &CGRect| r.size.width);
            if let Some(h) = crate::controls::height_for_width(*v as Id, width).filter(|h| (h - old.1).abs() > 0.5) {
                // As wide as it was given, and as tall as that makes it.
                *old = (old.0.min(width.ceil()), h);
                again = true;
            }
        }
        if !again {
            break;
        }
    }
    frames
}
/// A view that keeps its frame follows its superview as its autoresizing mask says.
fn stay(v: usize, add: &mut dyn FnMut(Equation)) {
    let Some(mut s) = view(v as Id) else { return };
    s.frame = grown(v as Id, s.frame, -1.0);
    let Some(over) = view(s.superview as Id).map(|o| o.frame.size) else { return };
    let up = s.superview;
    let bit = |b: usize| (s.autoresizing_mask >> b & 1) as f64;
    let (x, y, w, h) = (s.frame.origin.x, s.frame.origin.y, s.frame.size.width, s.frame.size.height);
    // From the top, so that what is under the view on the screen comes after it.
    let flipped = view_is_flipped(up);
    let top = if flipped { y } else { over.height - y - h };
    let (above, below) = if flipped { (bit(3), bit(5)) } else { (bit(5), bit(3)) };
    for (at, length, whole, start, before, own, after) in [(0, w, over.width, x, bit(0), bit(1), bit(2)), (1, h, over.height, top, above, bit(4), below)] {
        let parts = (before + own + after).max(1.0);
        // What stays put with nothing free keeps to the left, and to the bottom as it was.
        let before = if before + own + after == 0.0 && at == 1 && !flipped { 1.0 } else { before };
        let share = before / parts;
        add(Equation { terms: vec![(unknown(v, at), 1.0), (unknown(up, at), -1.0), (unknown(up, 2 + at), -share)], constant: share * whole - start, relation: Relation::Equal, priority: REQUIRED });
        let share = own / parts;
        add(Equation { terms: vec![(unknown(v, 2 + at), 1.0), (unknown(up, 2 + at), -share)], constant: share * whole - length, relation: Relation::Equal, priority: REQUIRED });
    }
}
/// The equations of a stack view.
fn arrange(v: usize, add: &mut dyn FnMut(Equation)) {
    use Relation::*;
    let s = stack(v as Id, |s| s.clone());
    let shown: Vec<(usize, usize)> = s
        .views
        .iter()
        .map(|(w, g)| (w.get() as usize, *g))
        .filter(|&(c, _)| c != 0 && view(c as Id).is_some_and(|x| x.superview == v && !(s.detaches && x.hidden)))
        .collect();
    let axis = s.vertical as usize;
    let (start, end, length, middle) = if s.vertical { (TOP, BOTTOM, HEIGHT, CENTER_Y) } else { (LEADING, TRAILING, WIDTH, CENTER_X) };
    let (first, last, thickness) = if s.vertical { (LEADING, TRAILING, WIDTH) } else { (TOP, BOTTOM, HEIGHT) };
    let [top, left, bottom, right] = s.insets;
    let (before, after, side_a, side_b) = if s.vertical { (top, bottom, left, right) } else { (left, right, top, bottom) };
    let mut tie = |a: (Terms, f64), r: Relation, b: (Terms, f64), by: f64, p: f32| add(equation(a, r, b, 1.0, by, p));
    // Across: inside the edges, and lined up; with nothing to hold it open, no larger than need be.
    for &(c, _) in &shown {
        tie(attribute(c, first), GreaterOrEqual, attribute(v, first), side_a, REQUIRED);
        tie(attribute(c, last), LessOrEqual, attribute(v, last), -side_b, s.clipping[1 - axis]);
        tie(attribute(v, last), Equal, attribute(c, last), side_b, s.hugging[1 - axis]);
        match s.alignment {
            a if a == thickness => {
                tie(attribute(c, first), Equal, attribute(v, first), side_a, LINED_UP);
                tie(attribute(c, last), Equal, attribute(v, last), -side_b, LINED_UP);
            }
            a if a == first || a == last => tie(attribute(c, a), Equal, attribute(v, a), if a == first { side_a } else { -side_b }, LINED_UP),
            LEFT if s.vertical => tie(attribute(c, LEFT), Equal, attribute(v, LEFT), left, LINED_UP),
            RIGHT if s.vertical => tie(attribute(c, RIGHT), Equal, attribute(v, RIGHT), -right, LINED_UP),
            FIRST_BASELINE | LAST_BASELINE if !s.vertical => tie(attribute(c, s.alignment), Equal, attribute(shown[0].0, s.alignment), 0.0, LINED_UP),
            _ => tie(attribute(c, if s.vertical { CENTER_X } else { CENTER_Y }), Equal, attribute(v, if s.vertical { CENTER_X } else { CENTER_Y }), (side_a - side_b) * 0.5, LINED_UP),
        }
    }
    let (Some(&(head, _)), Some(&(tail, _))) = (shown.first(), shown.last()) else {
        return tie(attribute(v, length), Equal, NOTHING, before + after, s.hugging[axis]);
    };
    let gap = |c: usize| s.after.iter().find(|a| a.0 == c).map_or(s.spacing, |a| a.1);
    if s.distribution == GRAVITY {
        let of = |g: usize| shown.iter().filter(move |c| if g == BEFORE { c.1 <= BEFORE } else if g == MIDDLE { c.1 == MIDDLE } else { c.1 > MIDDLE }).map(|c| c.0).collect::<Vec<_>>();
        let groups = [of(BEFORE), of(MIDDLE), of(3)];
        for g in &groups {
            g.windows(2).for_each(|w| tie(attribute(w[1], start), Equal, attribute(w[0], end), gap(w[0]), REQUIRED));
        }
        let full: Vec<&Vec<usize>> = groups.iter().filter(|g| !g.is_empty()).collect();
        for w in full.windows(2) {
            let (a, b) = (w[0][w[0].len() - 1], w[1][0]);
            tie(attribute(b, start), GreaterOrEqual, attribute(a, end), gap(a), REQUIRED);
        }
        if let Some(&c) = groups[0].first() {
            tie(attribute(c, start), Equal, attribute(v, start), before, REQUIRED);
        }
        if let Some(&c) = groups[2].last() {
            tie(attribute(c, end), Equal, attribute(v, end), -after, s.clipping[axis]);
        }
        if let (Some(&a), Some(&b)) = (groups[1].first(), groups[1].last()) {
            // The middle of the middle ones is the stack's.
            let mut both = attribute(a, start).0;
            both.extend(attribute(b, end).0);
            tie((both.into_iter().map(|(v, c)| (v, c * 0.5)).collect(), 0.0), Equal, attribute(v, middle), 0.0, 260.0);
        }
        tie(attribute(head, start), GreaterOrEqual, attribute(v, start), before, REQUIRED);
        tie(attribute(tail, end), LessOrEqual, attribute(v, end), -after, s.clipping[axis]);
        tie(attribute(v, end), Equal, attribute(tail, end), after, s.hugging[axis]);
        return;
    }
    tie(attribute(head, start), Equal, attribute(v, start), before, REQUIRED);
    tie(attribute(tail, end), Equal, attribute(v, end), -after, s.clipping[axis]);
    let exact = !matches!(s.distribution, EQUAL_SPACING | EQUAL_CENTERING);
    for w in shown.windows(2) {
        let (a, b) = (w[0].0, w[1].0);
        tie(attribute(b, start), if exact { Equal } else { GreaterOrEqual }, attribute(a, end), gap(a), REQUIRED);
        if !exact {
            tie(attribute(b, start), Equal, attribute(a, end), gap(a), 48.0);
        }
        if s.distribution == FILL_EQUALLY {
            tie(attribute(b, length), Equal, attribute(a, length), 0.0, 999.0);
        }
    }
    if s.distribution == FILL_PROPORTIONALLY {
        let natural = |c: usize| {
            let n = size_of(c as Id);
            (if s.vertical { n.1 } else { n.0 }).max(1.0)
        };
        for w in shown.windows(2) {
            add(equation(attribute(w[1].0, length), Equal, attribute(w[0].0, length), natural(w[1].0) / natural(w[0].0), 0.0, 999.0));
        }
        return;
    }
    // Three in a row at a time, each space or each step like the one before.
    let (from, to) = if s.distribution == EQUAL_CENTERING { (middle, middle) } else { (start, end) };
    if !exact {
        for w in shown.windows(3) {
            let step = |a: usize, b: usize| {
                let mut t = attribute(b, from).0;
                t.extend(attribute(a, to).0.into_iter().map(|(v, c)| (v, -c)));
                (t, 0.0)
            };
            let p = if s.distribution == EQUAL_CENTERING { 149.0 } else { REQUIRED };
            add(equation(step(w[1].0, w[2].0), Equal, step(w[0].0, w[1].0), 1.0, 0.0, p));
        }
    }
}

fn apply(root: usize, frames: &HashMap<usize, CGRect>) {
    let scale = obuntu_bridge_wayland::window_scale().max(1) as f64;
    let round = |v: f64| (v * scale).round() / scale;
    for v in crate::views::collect_view_subtree(root).into_iter().filter(|&v| v != root) {
        let Some(r) = frames.get(&v).filter(|_| !keeps_its_frame(v as Id)) else { continue };
        let Some(s) = view(v as Id) else { continue };
        let Some(over) = frames.get(&s.superview) else { continue };
        let with_edges = |v: usize, r: &CGRect| {
            let [t, l, b, right] = outside(v as Id);
            CGRect::new(r.origin.x - l, r.origin.y - t, r.size.width + l + right, r.size.height + t + b)
        };
        let (r, over) = (&with_edges(v, r), &with_edges(s.superview, over));
        // Edges fall on pixels, and sizes are what is between them.
        let (l, t) = (round(r.origin.x), round(r.origin.y));
        let (w, h) = (round(r.origin.x + r.size.width) - l, round(r.origin.y + r.size.height) - t);
        let (ol, ot) = (round(over.origin.x), round(over.origin.y));
        let foot = round(over.origin.y + over.size.height);
        let y = if view_is_flipped(s.superview) { t - ot } else { foot - t - h };
        let new = CGRect::new(l - ol, y, w.max(0.0), h.max(0.0));
        let near = |a: f64, b: f64| (a - b).abs() < 0.01;
        let f = s.frame;
        if !(near(f.origin.x, new.origin.x) && near(f.origin.y, new.origin.y) && near(f.size.width, new.size.width) && near(f.size.height, new.size.height)) {
            change_view_frame(v as Id, new);
        }
    }
    for (&g, r) in frames.iter().filter(|(&g, _)| is_a(g as Id, "NSLayoutGuide")) {
        let up = owner(g as Id) as usize;
        if let Some(o) = frames.get(&up) {
            let y = if view_is_flipped(up) { r.origin.y - o.origin.y } else { o.origin.y + o.size.height - r.origin.y - r.size.height };
            let origin = CGPoint { x: r.origin.x - o.origin.x, y };
            guide(g as Id, |g| g.frame = CGRect { origin, size: r.size });
        }
    }
}
/// Sends `layout` to the views that wait for it.
fn send_layout(root: usize) {
    for v in crate::views::collect_view_subtree(root) {
        if WAITING.lock().unwrap().remove(&v) {
            send(v as Id, "layout", &[]);
        }
    }
}
fn lay_out(root: usize) {
    if root == 0 {
        return;
    }
    let owner = view(root as Id).map_or(0, |v| v.window);
    let is_window = windows().lock().unwrap().get(&owner).is_some_and(|w| w.frame_view == root);
    if is_window {
        return lay_out_window(owner);
    }
    update_constraints(root);
    apply(root, &solve(root, Size::Own));
    send_layout(root);
}
thread_local!(static BUSY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
/// Lays out a window's content, making the window larger if it has to be.
pub(crate) fn lay_out_window(win: usize) {
    if BUSY.replace(true) {
        return;
    }
    let has_content = windows().lock().unwrap().get(&win).is_some_and(|w| w.content_view != 0);
    if has_content {
        // Laying out may change what is laid out; it settles in a few rounds or not at all.
        for _ in 0..4 {
            let above = crate::toolbar::above_content(win);
            let Some((content, frame_view, size)) = windows()
                .lock()
                .unwrap()
                .get(&win)
                .filter(|w| w.content_view != 0)
                .map(|w| (w.content_view, w.frame_view, CGSize { width: w.frame.size.width, height: (w.frame.size.height - above).max(0.0) }))
            else {
                break;
            };
            let now = CHANGES.load(SeqCst);
            has_seen(win, now);
            update_constraints(frame_view);
            let frames = solve(content, Size::Window(size.width, size.height));
            if let Some(r) = frames.get(&content) {
                let (w, h) = (r.size.width.ceil(), r.size.height.ceil());
                if w > size.width + 0.5 || h > size.height + 0.5 {
                    let sel = intern_sel("setContentSize:");
                    let f = class_getMethodImplementation(object_getClass(win as Id), sel) as usize;
                    obuntu_abi_darwin::guest_call::call_c_fp(f, &[win as u64, sel as u64], &[w.max(size.width), h.max(size.height)]);
                }
            }
            apply(content, &frames);
            send_layout(frame_view);
            if CHANGES.load(SeqCst) == now {
                break;
            }
        }
    }
    BUSY.set(false);
}
/// Before a window is shown: lays it out if anything about that changed.
pub(crate) fn before_showing(win: usize) {
    let resized = {
        let size = windows().lock().unwrap().get(&win).map(|w| (w.frame.size.width.to_bits(), w.frame.size.height.to_bits()));
        static LAST: Mutex<Vec<(usize, (u64, u64))>> = Mutex::new(Vec::new());
        let mut last = LAST.lock().unwrap();
        let Some(size) = size else { return };
        match last.iter_mut().find(|l| l.0 == win) {
            Some(l) => std::mem::replace(&mut l.1, size) != size,
            None => {
                last.push((win, size));
                true
            }
        }
    };
    let waits = !WAITING.lock().unwrap().is_empty() || !UPDATING.lock().unwrap().is_empty();
    // Each window is asked in turn, so one that was not changed is only looked at again.
    if waits || in_use() && (resized || seen(win) < CHANGES.load(SeqCst)) {
        lay_out_window(win);
    }
}

// ---------------------------------------------------------------- Interface files

/// Whether one of two is inside of the other.
fn within(a: Id, b: Id) -> bool {
    let (a, b) = (owner(a) as usize, owner(b) as usize);
    a != b && (above(a).contains(&b) || above(b).contains(&a))
}
/// Makes the constraints and stack views of an interface file, given its objects.
/// The constraints come back by their place in the file, for its outlets.
pub(crate) fn from_nib(archive: &crate::nib::NibArchive<'_>, known: &HashMap<usize, Id>) -> HashMap<usize, Id> {
    let mut objects = known.clone();
    // A view's own guides are named by it.
    for (&i, &v) in known.iter().filter(|(_, v)| is_a(**v, "NSView")) {
        for (key, g) in [("IBNSSafeAreaLayoutGuide", v_safe_guide as extern "C-unwind" fn(Id, Sel) -> Id), ("IBNSViewAutolayoutGuide", v_safe_guide)] {
            if let Some(o) = archive.resolve_obj_field(i, key).filter(|o| archive.objects[*o].class_name.contains("LayoutGuide")) {
                objects.insert(o, g(v, std::ptr::null()));
            }
        }
    }
    // Newer files list them, the view's own among those that were added to it.
    for (&i, &v) in known.iter().filter(|(_, v)| is_a(**v, "NSView")) {
        let Some(list) = archive.resolve_obj_field(i, "NSViewLayoutGuides") else { continue };
        for o in archive.resolve_array_objs(list) {
            if archive.objects[o].class_name != "NSLayoutGuide" {
                continue;
            }
            let g = match archive.resolve_string_field(o, "NSLayoutGuideIdentifier").as_deref() {
                Some("NSViewSafeAreaLayoutGuide") => v_safe_guide(v, std::ptr::null()),
                Some("NSViewLayoutMarginsGuide") => v_margins_guide(v, std::ptr::null()),
                name => {
                    let g = make(class("NSLayoutGuide"), Guide::default());
                    if let Some(n) = name {
                        gu_set_identifier(g, std::ptr::null(), text(n));
                    }
                    v_add_guide(v, std::ptr::null(), g);
                    g
                }
            };
            objects.insert(o, g);
        }
    }
    let objects = &objects;
    let find = |i: usize, key: &str| archive.resolve_obj_field(i, key).and_then(|o| objects.get(&o).copied()).unwrap_or(NIL);
    let real = |i: usize, key: &str| archive.resolve_real_field(i, key);
    let whole = |i: usize, key: &str| archive.resolve_int_field(i, key);
    let mut made: HashMap<usize, Id> = HashMap::new();
    for (i, _) in archive.objects.iter().enumerate().filter(|(_, o)| o.class_name == "NSLayoutConstraint" || o.class_name == "NSIBPrototypingLayoutConstraint") {
        let first = find(i, "NSFirstItem");
        if first.is_null() {
            continue;
        }
        let a = |new: &str, old: &str| whole(i, new).or(whole(i, old)).unwrap_or(0) as usize;
        let attributes = [a("NSFirstAttributeV2", "NSFirstAttribute"), a("NSSecondAttributeV2", "NSSecondAttribute")];
        let number = |new: &str, old: &str, usual: f64| real(i, new).or(real(i, old)).unwrap_or(usual);
        let c = objects.get(&i).copied().unwrap_or(NIL);
        // Some keep to the standard distance: from an edge of what they are in, or apart.
        let usual = if archive.get_field(i, "NSSymbolicConstant").is_none() {
            0.0
        } else if within(first, find(i, "NSSecondItem")) {
            20.0
        } else {
            BETWEEN
        };
        let new = new_constraint(class("NSLayoutConstraint"), first, find(i, "NSSecondItem"), attributes, whole(i, "NSRelation").unwrap_or(0) as isize, number("NSMultiplier", "NSMultiplier", 1.0), number("NSConstantV2", "NSConstant", usual));
        let priority = real(i, "NSPriority").unwrap_or(1000.0) as f32;
        constraint(new, |k| k.priority = priority);
        // Outlets were given the object made for it earlier.
        let c = if c.is_null() {
            new
        } else {
            let state = constraint(new, |k| k.clone());
            constraint(c, |k| *k = state);
            c
        };
        made.insert(i, c);
    }
    for (&i, &v) in objects {
        if let Some(list) = archive.resolve_obj_field(i, "NSViewConstraints") {
            archive.resolve_array_objs(list).iter().filter_map(|c| made.get(c)).for_each(|&c| set_active(c, true));
        }
        if archive.resolve_bool_field(i, "NSDoNotTranslateAutoresizingMask") == Some(true) {
            props::store(v, TRANSLATES, Kind::Int, 0);
        }
        for (key, keys) in [("NSHuggingPriority", HUGGING), ("NSAntiCompressionPriority", RESISTING)] {
            let pair = archive.resolve_string_field(i, key).unwrap_or_default();
            let pair: Vec<f64> = pair.trim_matches(['{', '}']).split(',').filter_map(|n| n.trim().parse().ok()).collect();
            if let [h, v2] = pair[..] {
                props::store(v, keys[0], Kind::Real, h.to_bits());
                props::store(v, keys[1], Kind::Real, v2.to_bits());
            }
        }
        if archive.get_field(i, "NSStackViewOrientation").is_none() || !is_a(v, "NSStackView") {
            continue;
        }
        let vertical = whole(i, "NSStackViewOrientation") == Some(1);
        let inset = |side: &str| real(i, &format!("NSStackViewEdgeInsets.{side}")).unwrap_or(0.0);
        let insets = [inset("top"), inset("left"), inset("bottom"), inset("right")];
        stack(v, |s| {
            s.vertical = vertical;
            s.alignment = whole(i, "NSStackViewAlignment").unwrap_or(if vertical { CENTER_X } else { CENTER_Y } as i64) as usize;
            s.spacing = real(i, "NSStackViewSpacing").unwrap_or(BETWEEN);
            // Files leave out gravity areas, which are the usual.
            s.distribution = whole(i, "NSStackViewdistribution").unwrap_or(GRAVITY as i64) as isize;
            s.insets = insets;
            s.detaches = archive.resolve_bool_field(i, "NSStackViewDetachesHiddenViews").unwrap_or(false);
            s.hugging = [real(i, "NSStackViewHorizontalHugging").unwrap_or(LOOSE as f64) as f32, real(i, "NSStackViewVerticalHugging").unwrap_or(LOOSE as f64) as f32];
            s.clipping = [real(i, "NSStackViewHorizontalClippingResistance").unwrap_or(1000.0) as f32, real(i, "NSStackViewVerticalClippingResistance").unwrap_or(1000.0) as f32];
        });
        for (key, gravity) in [("NSStackViewBeginningContainer", BEFORE), ("NSStackViewMiddleContainer", MIDDLE), ("NSStackViewEndContainer", 3)] {
            let Some(container) = archive.resolve_obj_field(i, key) else { continue };
            let Some(list) = archive.resolve_obj_field(container, "NSStackViewContainerNonDroppedViews") else { continue };
            for c in archive.resolve_array_objs(list).iter().filter_map(|c| objects.get(c)) {
                insert(v, *c, usize::MAX, gravity);
            }
        }
    }
    made
}

pub fn register() {
    use obuntu_abi_foundation::payload::override_method;
    let c = define::<Constraint>("NSLayoutConstraint", "NSObject");
    class_methods(c, &[
        ("constraintWithItem:attribute:relatedBy:toItem:attribute:multiplier:constant:", co_make as P),
        ("constraintsWithVisualFormat:options:metrics:views:", co_visual as P),
        ("activateConstraints:", co_activate as P),
        ("deactivateConstraints:", co_deactivate as P),
    ]);
    methods(c, &[
        ("init", init::<Constraint> as P),
        ("isActive", co_active as P),
        ("setActive:", co_set_active as P),
        ("constant", co_constant as P),
        ("setConstant:", co_set_constant as P),
        ("priority", co_priority as P),
        ("setPriority:", co_set_priority as P),
        ("multiplier", co_multiplier as P),
        ("relation", co_relation as P),
        ("firstItem", co_first as P),
        ("secondItem", co_second as P),
        ("firstAttribute", co_first_attribute as P),
        ("secondAttribute", co_second_attribute as P),
        ("firstAnchor", co_first_anchor as P),
        ("secondAnchor", co_second_anchor as P),
        ("identifier", co_identifier as P),
        ("setIdentifier:", co_set_identifier as P),
        ("shouldBeArchived", co_archived as P),
        ("setShouldBeArchived:", co_set_archived as P),
        ("description", co_description as P),
    ]);
    let a = define::<Anchor>("NSLayoutAnchor", "NSObject");
    methods(a, &[
        ("constraintEqualToAnchor:", an_to::<0> as P),
        ("constraintGreaterThanOrEqualToAnchor:", an_to::<1> as P),
        ("constraintLessThanOrEqualToAnchor:", an_to::<-1> as P),
        ("constraintEqualToAnchor:constant:", an_to_plus::<0> as P),
        ("constraintGreaterThanOrEqualToAnchor:constant:", an_to_plus::<1> as P),
        ("constraintLessThanOrEqualToAnchor:constant:", an_to_plus::<-1> as P),
        ("item", an_item as P),
        ("name", an_name as P),
        ("copyWithZone:", same as P),
    ]);
    let x = define::<Anchor>("NSLayoutXAxisAnchor", "NSLayoutAnchor");
    let y = define::<Anchor>("NSLayoutYAxisAnchor", "NSLayoutAnchor");
    for (axis, way) in [(x, "After"), (y, "Below")] {
        methods(axis, &[
            (&format!("constraintEqualToSystemSpacing{way}Anchor:multiplier:"), an_spaced::<0> as P),
            (&format!("constraintGreaterThanOrEqualToSystemSpacing{way}Anchor:multiplier:"), an_spaced::<1> as P),
            (&format!("constraintLessThanOrEqualToSystemSpacing{way}Anchor:multiplier:"), an_spaced::<-1> as P),
        ]);
    }
    let d = define::<Anchor>("NSLayoutDimension", "NSLayoutAnchor");
    methods(d, &[
        ("constraintEqualToConstant:", an_constant::<0> as P),
        ("constraintGreaterThanOrEqualToConstant:", an_constant::<1> as P),
        ("constraintLessThanOrEqualToConstant:", an_constant::<-1> as P),
        ("constraintEqualToAnchor:multiplier:", an_times::<0> as P),
        ("constraintGreaterThanOrEqualToAnchor:multiplier:", an_times::<1> as P),
        ("constraintLessThanOrEqualToAnchor:multiplier:", an_times::<-1> as P),
        ("constraintEqualToAnchor:multiplier:constant:", an_times_plus::<0> as P),
        ("constraintGreaterThanOrEqualToAnchor:multiplier:constant:", an_times_plus::<1> as P),
        ("constraintLessThanOrEqualToAnchor:multiplier:constant:", an_times_plus::<-1> as P),
    ]);
    let g = define::<Guide>("NSLayoutGuide", "NSObject");
    let v = class("NSView");
    for (name, f) in ANCHORS {
        methods(v, &[(name, f as P)]);
        methods(g, &[(name, f as P)]);
    }
    methods(g, &[
        ("init", init::<Guide> as P),
        ("owningView", gu_owner as P),
        ("setOwningView:", gu_set_owner as P),
        ("identifier", gu_identifier as P),
        ("setIdentifier:", gu_set_identifier as P),
        ("frame", gu_frame as P),
    ]);
    let replace = |c: Id, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    replace(v, &[
        (TRANSLATES, v_translates as P),
        ("setTranslatesAutoresizingMaskIntoConstraints:", v_set_translates as P),
        ("intrinsicContentSize", v_no_size as P),
        ("alignmentRectInsets", v_edges as P),
        ("alignmentRectForFrame:", v_alignment_rect as P),
        ("frameForAlignmentRect:", v_frame_for as P),
        ("invalidateIntrinsicContentSize", v_size_changed as P),
        ("fittingSize", v_fitting as P),
        ("contentHuggingPriorityForOrientation:", v_hugging as P),
        ("setContentHuggingPriority:forOrientation:", v_set_hugging as P),
        ("contentCompressionResistancePriorityForOrientation:", v_resisting as P),
        ("setContentCompressionResistancePriority:forOrientation:", v_set_resisting as P),
        ("constraints", v_constraints as P),
        ("addConstraint:", v_add_constraint as P),
        ("addConstraints:", co_activate as P),
        ("removeConstraint:", v_remove_constraint as P),
        ("removeConstraints:", co_deactivate as P),
        ("layoutSubtreeIfNeeded", v_layout_subtree as P),
        ("needsLayout", v_needs_layout as P),
        ("setNeedsLayout:", v_set_needs_layout as P),
        ("needsUpdateConstraints", v_needs_update as P),
        ("setNeedsUpdateConstraints:", v_set_needs_update as P),
        ("updateConstraints", v_update as P),
        ("updateConstraintsForSubtreeIfNeeded", v_update_subtree as P),
        ("addLayoutGuide:", v_add_guide as P),
        ("removeLayoutGuide:", v_remove_guide as P),
        ("layoutGuides", v_guides as P),
        ("safeAreaLayoutGuide", v_safe_guide as P),
        ("layoutMarginsGuide", v_margins_guide as P),
    ]);
    replace(class("NSWindow"), &[("layoutIfNeeded", w_layout as P), ("contentLayoutGuide", w_content_guide as P)]);
    grid::register();
    let s = obuntu_abi_foundation::payload::subclass("NSStackView", "NSView");
    obuntu_abi_foundation::payload::override_class_method(s as *mut _, "stackViewWithViews:", st_with_views as P);
    replace(s, &[
        ("addArrangedSubview:", st_add as P),
        ("insertArrangedSubview:atIndex:", st_insert as P),
        ("removeArrangedSubview:", st_remove as P),
        ("arrangedSubviews", st_views as P),
        ("views", st_views as P),
        ("addView:inGravity:", st_add_in as P),
        ("insertView:atIndex:inGravity:", st_insert_in as P),
        ("removeView:", st_remove_view as P),
        ("viewsInGravity:", st_views_in as P),
        ("setViews:inGravity:", st_set_views_in as P),
        ("orientation", st_orientation as P),
        ("setOrientation:", st_set_orientation as P),
        ("alignment", st_alignment as P),
        ("setAlignment:", st_set_alignment as P),
        ("spacing", st_spacing as P),
        ("setSpacing:", st_set_spacing as P),
        ("distribution", st_distribution as P),
        ("setDistribution:", st_set_distribution as P),
        ("edgeInsets", st_insets as P),
        ("setEdgeInsets:", st_set_insets as P),
        ("detachesHiddenViews", st_detaches as P),
        ("setDetachesHiddenViews:", st_set_detaches as P),
        ("setCustomSpacing:afterView:", st_set_after as P),
        ("customSpacingAfterView:", st_after as P),
        ("setHuggingPriority:forOrientation:", st_set_hugging as P),
        ("huggingPriorityForOrientation:", st_hugging as P),
        ("setClippingResistancePriority:forOrientation:", st_set_clipping as P),
        ("clippingResistancePriorityForOrientation:", st_clipping as P),
        ("delegate", st_delegate as P),
        ("setDelegate:", st_set_delegate as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::{make_button, make_text_field, make_view_with_frame, view_add_subview};

    fn plain(parent: Id) -> Id {
        let v = make_view_with_frame(CGRect::default());
        send(v, "setTranslatesAutoresizingMaskIntoConstraints:", &[0]);
        view_add_subview(parent, v);
        v
    }
    fn tie(a: Id, x: &str, b: Id, y: &str, c: f64) -> Id {
        let k = related(send(a, x, &[]), if b.is_null() { NIL } else { send(b, y, &[]) }, 0, 1.0, c);
        set_active(k, true);
        k
    }
    fn frame(v: Id) -> [f64; 4] {
        let f = view(v).unwrap().frame;
        [f.origin.x, f.origin.y, f.size.width, f.size.height]
    }
    fn window(w: u32, h: u32) -> (Id, Id) {
        crate::init_appkit_classes();
        let win = crate::window::create_window("layout", w, h);
        (win, send(win, "contentView", &[]))
    }

    #[test]
    fn a_change_reaches_every_window() {
        let (one, a) = window(200, 100);
        let (two, b) = window(200, 100);
        let labels = [a, b].map(|c| {
            let t = make_text_field("a", CGRect::default());
            send(t, "setTranslatesAutoresizingMaskIntoConstraints:", &[0]);
            view_add_subview(c, t);
            tie(t, "leadingAnchor", c, "leadingAnchor", 0.0);
            t
        });
        let show = || [one, two].iter().for_each(|w| before_showing(*w as usize));
        show();
        let before = labels.map(|l| frame(l)[2]);
        labels.iter().for_each(|l| {
            send(*l, "setStringValue:", &[text("a good deal longer") as usize]);
        });
        show();
        let after = labels.map(|l| frame(l)[2]);
        assert!(after[0] > before[0] && after[1] > before[1], "{before:?} {after:?}");
        [one, two].iter().for_each(|w| drop(windows().lock().unwrap().remove(&(*w as usize))));
    }

    #[test]
    fn views_go_where_their_constraints_say() {
        let (win, content) = window(300, 200);
        let (a, b) = (plain(content), plain(content));
        tie(a, "leadingAnchor", content, "leadingAnchor", 10.0);
        tie(a, "topAnchor", content, "topAnchor", 20.0);
        let wide = tie(a, "widthAnchor", NIL, "", 100.0);
        tie(a, "bottomAnchor", content, "bottomAnchor", -30.0);
        tie(b, "leadingAnchor", a, "trailingAnchor", 5.0);
        tie(b, "trailingAnchor", content, "trailingAnchor", 0.0);
        tie(b, "centerYAnchor", a, "centerYAnchor", 0.0);
        tie(b, "heightAnchor", NIL, "", 40.0);
        send(win, "layoutIfNeeded", &[]);
        // Frames count up from the foot of the window.
        assert_eq!((frame(a), frame(b)), ([10.0, 30.0, 100.0, 150.0], [115.0, 85.0, 185.0, 40.0]));
        co_set_constant(wide, std::ptr::null(), 50.0);
        send(content, "layoutSubtreeIfNeeded", &[]);
        assert_eq!(frame(b), [65.0, 85.0, 235.0, 40.0]);
        assert_eq!(nsarray_to_vec(send(content, "constraints", &[])).unwrap().len(), 6);
        // A view that leaves takes its ties with it.
        send(a, "removeFromSuperview", &[]);
        assert_eq!(nsarray_to_vec(send(content, "constraints", &[])).unwrap().len(), 1);
    }

    #[test]
    fn windows_grow_and_text_wraps() {
        let (win, content) = window(100, 100);
        let long = make_text_field("Some words that go on for rather longer than one line of this window", CGRect::default());
        send(long, "setTranslatesAutoresizingMaskIntoConstraints:", &[0]);
        view_add_subview(content, long);
        for (a, c) in [("leadingAnchor", 0.0), ("topAnchor", 0.0)] {
            tie(long, a, content, a, c);
        }
        tie(content, "trailingAnchor", long, "trailingAnchor", 0.0);
        tie(long, "widthAnchor", NIL, "", 160.0);
        let foot = related(send(content, "bottomAnchor", &[]), send(long, "bottomAnchor", &[]), 1, 1.0, 10.0);
        set_active(foot, true);
        send(win, "layoutIfNeeded", &[]);
        let f = frame(long);
        assert!(f[0] == -2.0 && f[2] == 164.0 && f[3] >= 48.0, "a label is lined up by its text: {f:?}");
        assert_eq!(windows().lock().unwrap()[&(win as usize)].frame.size.width, 160.0);
    }

    #[test]
    fn stacks_line_up_what_is_in_them() {
        let (win, content) = window(400, 100);
        let of = |n: usize| {
            let s = send(class("NSStackView"), "stackViewWithViews:", &[array((0..n).map(|_| {
                let v = make_view_with_frame(CGRect::default());
                tie(v, "heightAnchor", NIL, "", 20.0);
                v
            }).collect()) as usize]);
            view_add_subview(content, s);
            for a in ["leadingAnchor", "trailingAnchor", "topAnchor", "bottomAnchor"] {
                tie(s, a, content, a, 0.0);
            }
            s
        };
        let s = of(3);
        send(s, "setDistribution:", &[FILL_EQUALLY as usize]);
        st_set_spacing(s, std::ptr::null(), 20.0);
        send(win, "layoutIfNeeded", &[]);
        let all = nsarray_to_vec(send(s, "arrangedSubviews", &[])).unwrap();
        let at: Vec<[f64; 4]> = all.iter().map(|&v| frame(v)).collect();
        assert_eq!(at, [[0.0, 40.0, 120.0, 20.0], [140.0, 40.0, 120.0, 20.0], [280.0, 40.0, 120.0, 20.0]]);
        // One that is hidden leaves its place to the others.
        send(all[1], "setHidden:", &[1]);
        send(win, "layoutIfNeeded", &[]);
        assert_eq!((frame(all[0])[2], frame(all[2])[0]), (190.0, 210.0));
        send(s, "removeFromSuperview", &[]);

        // Buttons are as wide as they are; the space goes between them.
        let s = send(class("NSStackView"), "stackViewWithViews:", &[array(vec![make_button("One", CGRect::default()), make_button("Two two", CGRect::default())]) as usize]);
        view_add_subview(content, s);
        for a in ["leadingAnchor", "trailingAnchor", "topAnchor", "bottomAnchor"] {
            tie(s, a, content, a, 0.0);
        }
        send(s, "setDistribution:", &[EQUAL_SPACING as usize]);
        send(win, "layoutIfNeeded", &[]);
        let all = nsarray_to_vec(send(s, "arrangedSubviews", &[])).unwrap();
        let (a, b) = (frame(all[0]), frame(all[1]));
        assert!(a[0] == 0.0 && b[0] + b[2] == 400.0 && a[2] < 80.0 && b[2] > a[2], "{a:?} {b:?}");
    }

    #[test]
    fn pictures_of_constraints_are_read() {
        let (win, content) = window(300, 100);
        let (a, b) = (plain(content), plain(content));
        let views = send(class("NSMutableDictionary"), "dictionary", &[]);
        for (v, n) in [(a, "a"), (b, "b")] {
            send(views, "setObject:forKey:", &[v as usize, text(n) as usize]);
        }
        let read = |f: &str, options: usize| co_visual(NIL, std::ptr::null(), text(f), options, NIL, views);
        co_activate(NIL, std::ptr::null(), read("H:|-[a(80)]-12-[b(>=10)]-|", 1 << TOP | 1 << BOTTOM));
        co_activate(NIL, std::ptr::null(), read("V:|-5-[a]-(>=5)-|", 0));
        co_activate(NIL, std::ptr::null(), read("V:[a(30)]", 0));
        send(win, "layoutIfNeeded", &[]);
        assert_eq!((frame(a), frame(b)), ([20.0, 65.0, 80.0, 30.0], [112.0, 65.0, 168.0, 30.0]));
    }

    /// Interface files keep the frames Apple's layout gave their views, to compare with. Run
    /// with `OBUNTU_TEST_NIBS` set to a folder of them; the font sizes of the two systems
    /// differ, so views that depend on text are told apart.
    #[test]
    fn interface_files_are_laid_out_as_apple_did() {
        let Some(folder) = std::env::var_os("OBUNTU_TEST_NIBS") else { return };
        crate::init_appkit_classes();
        let mut files = Vec::new();
        let mut folders = vec![std::path::PathBuf::from(folder)];
        while let Some(f) = folders.pop() {
            for e in std::fs::read_dir(f).into_iter().flatten().flatten().map(|e| e.path()) {
                if e.is_dir() { folders.push(e) } else if e.extension().is_some_and(|x| x == "nib") { files.push(e) }
            }
        }
        let (mut right, mut wrong) = (0, 0);
        for file in files {
            let Ok(bytes) = std::fs::read(&file) else { continue };
            let Some(archive) = crate::nib::parse_nib_archive(&bytes) else { continue };
            let known: HashSet<usize> = store().lock().unwrap().views.keys().copied().collect();
            crate::storyboard::instantiate_scene_nib_archive(&archive, NIL, NIL, None, NIL);
            let new: Vec<usize> = store().lock().unwrap().views.keys().copied().filter(|v| !known.contains(v)).collect();
            let framed = |v: usize| is_a(v as Id, "NSThemeFrame");
            for &root in new.iter().filter(|&&v| !framed(v)).filter(|&&v| view(v as Id).is_some_and(|x| x.superview == 0 || !new.contains(&x.superview) || framed(x.superview))) {
                let tree = crate::views::collect_view_subtree(root);
                let before: HashMap<usize, [f64; 4]> = tree.iter().map(|&v| (v, frame(v as Id))).collect();
                apply(root, &solve(root, Size::Own));
                for v in tree.into_iter().filter(|&v| v != root && !keeps_its_frame(v as Id)) {
                    let (a, b) = (before[&v], frame(v as Id));
                    if a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 1.0) {
                        right += 1;
                    } else {
                        wrong += 1;
                        eprintln!("{} {} {a:?} but {b:?} \"{}\"", file.file_name().unwrap().to_string_lossy(), obuntu_abi_foundation::payload::class_name_of(v as Id), view(v as Id).unwrap().text);
                    }
                }
            }
        }
        eprintln!("{right} views where Apple put them, {wrong} not");
    }
}
