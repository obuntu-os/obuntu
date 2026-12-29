//! `NSTextStorage`, `NSLayoutManager` and `NSTextContainer`: text that tells those who show
//! it when it changes, and where on the page each of its characters is.
//!
//! Here a glyph is a character: glyph numbers and character numbers are the same.

use crate::rich::rich;
use obuntu_abi_foundation::attributed::NSRange;
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_objc::runtime::class_getMethodImplementation;
use obuntu_abi_objc::selector::intern_sel;
use obuntu_bridge_cg::typeset::{layout, Layout, Paragraph, Rich};
use obuntu_bridge_cg::{CGPoint, CGRect, CGSize};
use std::sync::Arc;

pub(crate) const NOT_FOUND: usize = isize::MAX as usize;
pub(crate) fn range(location: usize, length: usize) -> NSRange {
    NSRange { location, length }
}
fn number(o: Id, m: &str) -> usize {
    send(o, m, &[]) as usize
}

// ---------------------------------------------------------------- NSTextStorage

#[derive(Default)]
struct Edits {
    depth: usize,
    /// What changed: characters 2, attributes 1.
    mask: usize,
    range: Option<NSRange>,
    delta: isize,
    managers: Vec<usize>,
}
fn edits<R>(s: Id, f: impl FnOnce(&mut Edits) -> R) -> R {
    with::<Edits, R>(props::companion::<Edits>(s, "edits"), f)
}
/// The method the class above text storage has.
fn above(m: &str) -> usize {
    class_getMethodImplementation(class("NSMutableAttributedString") as *const _, intern_sel(m)) as usize
}
const CHARACTERS: usize = 2;
const ATTRIBUTES: usize = 1;
extern "C-unwind" fn ts_replace(this: Id, s: Sel, r: NSRange, new: Id) {
    let f: extern "C-unwind" fn(Id, Sel, NSRange, Id) = unsafe { std::mem::transmute(above("replaceCharactersInRange:withString:")) };
    f(this, s, r, new);
    let n = if new.is_null() { 0 } else { number(new, "length") };
    ts_edited(this, s, CHARACTERS, r, n as isize - r.length as isize);
}
extern "C-unwind" fn ts_set(this: Id, s: Sel, a: Id, r: NSRange) {
    let f: extern "C-unwind" fn(Id, Sel, Id, NSRange) = unsafe { std::mem::transmute(above("setAttributes:range:")) };
    f(this, s, a, r);
    ts_edited(this, s, ATTRIBUTES, r, 0);
}
extern "C-unwind" fn ts_begin(this: Id, _: Sel) {
    edits(this, |e| e.depth += 1);
}
extern "C-unwind" fn ts_end(this: Id, _: Sel) {
    let due = edits(this, |e| {
        e.depth = e.depth.saturating_sub(1);
        e.depth == 0 && e.mask != 0
    });
    if due {
        send(this, "processEditing", &[]);
    }
}
/// `range` is what was there before, and `delta` how much longer it is now.
extern "C-unwind" fn ts_edited(this: Id, _: Sel, mask: usize, r: NSRange, delta: isize) {
    let due = edits(this, |e| {
        e.mask |= mask;
        let now = range(r.location, r.length.saturating_add_signed(delta));
        e.range = Some(match e.range {
            None => now,
            Some(o) => {
                let from = o.location.min(now.location);
                let to = (o.location + o.length).saturating_add_signed(delta).max(now.location + now.length);
                range(from, to - from)
            }
        });
        e.delta += delta;
        e.depth == 0
    });
    if due {
        send(this, "processEditing", &[]);
    }
}
extern "C-unwind" fn ts_process(this: Id, _: Sel) {
    let (mask, r, delta, managers) = edits(this, |e| (e.mask, e.range.unwrap_or_default(), e.delta, e.managers.clone()));
    let delegate = send(this, "delegate", &[]);
    // Changes a delegate makes now are part of this one.
    edits(this, |e| e.depth += 1);
    notify("NSTextStorageWillProcessEditingNotification", this, NIL);
    let tell = |m: &str| {
        if responds(delegate, m) {
            let f = class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(delegate), intern_sel(m)) as usize;
            obuntu_abi_darwin::guest_call::call_c(f, &[delegate as u64, intern_sel(m) as u64, this as u64, mask as u64, r.location as u64, r.length as u64, delta as u64]);
        }
    };
    tell("textStorage:willProcessEditing:range:changeInLength:");
    tell("textStorage:didProcessEditing:range:changeInLength:");
    notify("NSTextStorageDidProcessEditingNotification", this, NIL);
    edits(this, |e| {
        e.depth -= 1;
        (e.mask, e.range, e.delta) = (0, None, 0);
    });
    for m in managers {
        changed(m as Id, mask & CHARACTERS != 0, r, delta);
    }
}
extern "C-unwind" fn ts_mask(this: Id, _: Sel) -> usize {
    edits(this, |e| e.mask)
}
extern "C-unwind" fn ts_range(this: Id, _: Sel) -> NSRange {
    edits(this, |e| e.range.unwrap_or(range(NOT_FOUND, 0)))
}
extern "C-unwind" fn ts_delta(this: Id, _: Sel) -> isize {
    edits(this, |e| e.delta)
}
extern "C-unwind" fn ts_managers(this: Id, _: Sel) -> Id {
    array(edits(this, |e| e.managers.iter().map(|&m| m as Id).collect()))
}
extern "C-unwind" fn ts_add_manager(this: Id, _: Sel, m: Id) {
    if m.is_null() || edits(this, |e| e.managers.contains(&(m as usize))) {
        return;
    }
    // The storage holds on to its managers.
    objc_retain(m);
    edits(this, |e| e.managers.push(m as usize));
    props::store(m, "textStorage", Kind::Assign, this as u64);
    forget(m);
}
extern "C-unwind" fn ts_remove_manager(this: Id, _: Sel, m: Id) {
    let had = edits(this, |e| {
        let n = e.managers.len();
        e.managers.retain(|&x| x != m as usize);
        e.managers.len() < n
    });
    if had {
        props::store(m, "textStorage", Kind::Assign, 0);
        forget(m);
        objc_autorelease(m);
    }
}
fn whole(this: Id) -> NSRange {
    range(0, number(this, "length"))
}
extern "C-unwind" fn ts_font(this: Id, _: Sel) -> Id {
    if whole(this).length == 0 { NIL } else { send(this, "attribute:atIndex:effectiveRange:", &[text("NSFont") as usize, 0, 0]) }
}
fn set_all(this: Id, name: &str, v: Id) {
    let r = whole(this);
    if r.length > 0 {
        let d = send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[v as usize, text(name) as usize]);
        send(this, "addAttributes:range:", &[d as usize, r.location, r.length]);
    }
}
extern "C-unwind" fn ts_set_font(this: Id, _: Sel, f: Id) {
    set_all(this, "NSFont", f);
}
extern "C-unwind" fn ts_color(this: Id, _: Sel) -> Id {
    if whole(this).length == 0 { NIL } else { send(this, "attribute:atIndex:effectiveRange:", &[text("NSColor") as usize, 0, 0]) }
}
extern "C-unwind" fn ts_set_color(this: Id, _: Sel, c: Id) {
    set_all(this, "NSColor", c);
}

// ---------------------------------------------------------------- NSLayoutManager

#[derive(Default)]
struct Manager {
    containers: Vec<Held>,
    /// The text laid out, until something changes.
    page: Option<Arc<Page>>,
    looks: crate::temporary::Looks,
}
/// The looks laid over the text of a layout manager.
pub(crate) struct Shown;
impl Shown {
    pub(crate) fn read<R>(m: Id, f: impl FnOnce(&crate::temporary::Looks) -> R) -> R {
        manager(m, |m| f(&m.looks))
    }
    /// Changes them, and has the text drawn again.
    pub(crate) fn change<R>(m: Id, f: impl FnOnce(&mut crate::temporary::Looks) -> R) -> R {
        let r = manager(m, |m| {
            m.page = None;
            f(&mut m.looks)
        });
        for c in manager(m, |m| m.containers.iter().map(Held::get).collect::<Vec<_>>()) {
            let v = send(c, "textView", &[]);
            if !v.is_null() {
                crate::views::mark_window_of_view_dirty(v as usize);
            }
        }
        r
    }
}
/// Laid out text, as points of the container.
pub(crate) struct Page {
    pub rich: Rich,
    pub lines: Layout,
    pub width: f64,
    pub padding: f64,
    look: usize,
}
fn manager<R>(m: Id, f: impl FnOnce(&mut Manager) -> R) -> R {
    with::<Manager, R>(m, f)
}
fn storage(m: Id) -> Id {
    props::load(m, "textStorage") as Id
}
fn container(m: Id) -> Id {
    manager(m, |m| m.containers.first().map_or(NIL, Held::get))
}
pub(crate) fn forget(m: Id) {
    manager(m, |m| m.page = None);
}
fn changed(m: Id, characters: bool, r: NSRange, delta: isize) {
    forget(m);
    if characters {
        manager(m, |m| m.looks.moved(r.location..r.location + r.length, delta));
    }
    for c in manager(m, |m| m.containers.iter().map(Held::get).collect::<Vec<_>>()) {
        let v = send(c, "textView", &[]);
        if !v.is_null() {
            crate::text_view::storage_changed(v, characters, r, delta);
        }
    }
}
pub(crate) fn page(m: Id) -> Arc<Page> {
    // Colours are others in the dark, and the text is laid out with them in it.
    let v = send(container(m), "textView", &[]);
    let look = if v.is_null() { crate::appearance::current() } else { crate::appearance::of(v as usize) };
    if let Some(p) = manager(m, |m| m.page.clone()).filter(|p| p.look == look as usize) {
        return p;
    }
    crate::appearance::drawing(look, || new_page(m, look as usize))
}
fn new_page(m: Id, look: usize) -> Arc<Page> {
    let (s, c) = (storage(m), container(m));
    let size = with::<Shape, _>(c, |s| s.size);
    let padding = props::load_or(c, "lineFragmentPadding", 5f64.to_bits());
    let padding = if c.is_null() { 0.0 } else { f64::from_bits(padding) };
    let width = if size.width > 0.0 { size.width } else { f64::INFINITY };
    let mut r = if s.is_null() { Rich::default() } else { rich(s, &Paragraph::default()) };
    manager(m, |m| m.looks.paint(&mut r));
    let v = send(c, "textView", &[]);
    if !v.is_null() && props::load(v, "secure") != 0 {
        // As many dots as there are units, so that places in the text stay the same.
        let dots = "\u{2022}".repeat(r.text.encode_utf16().count());
        let style = r.runs[0].1.clone();
        r = Rich::plain(dots, style, r.paragraphs[0].1.clone());
    }
    let lines = layout(&r, (width - 2.0 * padding).max(1.0), if c.is_null() { 0 } else { number(c, "maximumNumberOfLines") });
    let p = Arc::new(Page { rich: r, lines, width, padding, look });
    manager(m, |m| m.page = Some(p.clone()));
    let d = send(m, "delegate", &[]);
    if responds(d, "layoutManager:didCompleteLayoutForTextContainer:atEnd:") {
        send(d, "layoutManager:didCompleteLayoutForTextContainer:atEnd:", &[m as usize, c as usize, 1]);
    }
    p
}
impl Page {
    /// The box of the line a character is on, over all of the container's width.
    pub fn line(&self, i: usize) -> (CGRect, CGRect, NSRange) {
        let n = self.lines.line_of(self.rich.byte(i));
        let Some(l) = self.lines.lines.get(n) else { return Default::default() };
        let (from, to) = (self.rich.utf16(l.range.start), self.rich.utf16(l.range.end));
        let width = if self.width.is_finite() { self.width } else { l.width + 2.0 * self.padding };
        (CGRect::new(0.0, l.top, width, l.height), CGRect::new(l.left, l.top, l.width + 2.0 * self.padding, l.height), range(from, to - from))
    }
    pub fn boxes(&self, r: NSRange) -> Vec<CGRect> {
        let bytes = self.rich.byte(r.location)..self.rich.byte(r.location + r.length);
        self.lines.boxes(bytes).into_iter().map(|b| CGRect::new(b.origin.x + self.padding, b.origin.y, b.size.width, b.size.height)).collect()
    }
    /// Where the caret stands before a character: its left, top and height.
    pub fn caret(&self, i: usize) -> (f64, f64, f64) {
        let at = self.rich.byte(i);
        let n = self.lines.line_of(at);
        let l = self.lines.lines.get(n);
        (self.lines.x_of(n, at) + self.padding, l.map_or(0.0, |l| l.top), l.map_or(16.0, |l| l.ascent + l.descent))
    }
    pub fn at(&self, p: CGPoint) -> usize {
        self.rich.utf16(self.lines.at(&self.rich, p.x - self.padding, p.y))
    }
    /// The character under a point, rather than the nearest place between two.
    fn under(&self, p: CGPoint) -> (usize, f64) {
        let x = p.x - self.padding;
        let Some(l) = self.lines.lines.iter().find(|l| p.y < l.top + l.height).or(self.lines.lines.last()) else { return (0, 0.0) };
        let x = x - l.left;
        let Some(c) = l.clusters.iter().find(|c| x < c.x + c.advance).or(l.clusters.last()) else { return (self.rich.utf16(l.range.start), 0.0) };
        (self.rich.utf16(c.range.start), if c.advance > 0.0 { ((x - c.x) / c.advance).clamp(0.0, 1.0) } else { 0.0 })
    }
}
fn around(boxes: Vec<CGRect>) -> CGRect {
    boxes.into_iter().reduce(|a, b| {
        let (x, y) = (a.origin.x.min(b.origin.x), a.origin.y.min(b.origin.y));
        let (r, f) = ((a.origin.x + a.size.width).max(b.origin.x + b.size.width), (a.origin.y + a.size.height).max(b.origin.y + b.size.height));
        CGRect::new(x, y, r - x, f - y)
    }).unwrap_or_default()
}
extern "C-unwind" fn lm_containers(this: Id, _: Sel) -> Id {
    array(manager(this, |m| m.containers.iter().map(Held::get).collect()))
}
extern "C-unwind" fn lm_add(this: Id, _: Sel, c: Id) {
    let n = manager(this, |m| m.containers.len());
    lm_insert(this, std::ptr::null(), c, n);
}
extern "C-unwind" fn lm_insert(this: Id, _: Sel, c: Id, i: usize) {
    if c.is_null() {
        return;
    }
    let c_ = Held::new(c);
    manager(this, |m| {
        let i = i.min(m.containers.len());
        m.containers.insert(i, c_);
        m.page = None;
    });
    props::store(c, "layoutManager", Kind::Assign, this as u64);
}
extern "C-unwind" fn lm_remove(this: Id, _: Sel, i: usize) {
    let gone = manager(this, |m| {
        m.page = None;
        (i < m.containers.len()).then(|| m.containers.remove(i))
    });
    if let Some(c) = gone {
        props::store(c.get(), "layoutManager", Kind::Assign, 0);
    }
}
extern "C-unwind" fn lm_set_storage(this: Id, _: Sel, s: Id) {
    if s.is_null() { props::store(this, "textStorage", Kind::Assign, 0) } else { ts_add_manager(s, std::ptr::null(), this) }
    forget(this);
}
extern "C-unwind" fn lm_replace_storage(this: Id, _: Sel, s: Id) {
    let old = storage(this);
    objc_autorelease(objc_retain(this));
    if !old.is_null() {
        ts_remove_manager(old, std::ptr::null(), this);
    }
    ts_add_manager(s, std::ptr::null(), this);
}
extern "C-unwind" fn lm_text(this: Id, _: Sel) -> Id {
    storage(this)
}
extern "C-unwind" fn lm_ensure(this: Id, _: Sel) {
    page(this);
}
extern "C-unwind" fn lm_forget(this: Id, _: Sel) {
    forget(this);
}
extern "C-unwind" fn lm_used(this: Id, _: Sel, _: Id) -> CGRect {
    let p = page(this);
    CGRect::new(0.0, 0.0, p.lines.width + 2.0 * p.padding, p.lines.height)
}
extern "C-unwind" fn lm_box(this: Id, _: Sel, r: NSRange, _: Id) -> CGRect {
    let p = page(this);
    if r.length == 0 {
        let (x, y, h) = p.caret(r.location);
        return CGRect::new(x, y, 0.0, h);
    }
    around(p.boxes(r))
}
extern "C-unwind" fn lm_line(this: Id, _: Sel, i: usize, out: *mut NSRange) -> CGRect {
    let (r, _, g) = page(this).line(i);
    if !out.is_null() {
        unsafe { *out = g };
    }
    r
}
extern "C-unwind" fn lm_line_used(this: Id, _: Sel, i: usize, out: *mut NSRange) -> CGRect {
    let (_, r, g) = page(this).line(i);
    if !out.is_null() {
        unsafe { *out = g };
    }
    r
}
/// From the corner of its line to where the character stands on it.
extern "C-unwind" fn lm_location(this: Id, _: Sel, i: usize) -> CGPoint {
    let p = page(this);
    let l = p.lines.lines.get(p.lines.line_of(p.rich.byte(i))).map_or(0.0, |l| l.ascent);
    CGPoint { x: p.caret(i).0, y: l }
}
extern "C-unwind" fn lm_glyphs_of(this: Id, _: Sel, _: Id) -> NSRange {
    range(0, lm_count(this, std::ptr::null()))
}
extern "C-unwind" fn lm_count(this: Id, _: Sel) -> usize {
    let s = storage(this);
    if s.is_null() { 0 } else { number(s, "length") }
}
extern "C-unwind" fn lm_same_range(_: Id, _: Sel, r: NSRange, out: *mut NSRange) -> NSRange {
    if !out.is_null() {
        unsafe { *out = r };
    }
    r
}
extern "C-unwind" fn lm_same_index(_: Id, _: Sel, i: usize) -> usize {
    i
}
extern "C-unwind" fn lm_valid(this: Id, _: Sel, i: usize) -> bool {
    i < lm_count(this, std::ptr::null())
}
extern "C-unwind" fn lm_at(this: Id, _: Sel, p: CGPoint, _: Id) -> usize {
    page(this).under(p).0
}
extern "C-unwind" fn lm_at_part(this: Id, _: Sel, p: CGPoint, _: Id, part: *mut f64) -> usize {
    let (i, f) = page(this).under(p);
    if !part.is_null() {
        unsafe { *part = f };
    }
    i
}
extern "C-unwind" fn lm_in_box(this: Id, _: Sel, r: CGRect, _: Id) -> NSRange {
    let p = page(this);
    let (top, foot) = (r.origin.y, r.origin.y + r.size.height);
    let mut seen = p.lines.lines.iter().filter(|l| l.top + l.height > top && l.top < foot);
    let Some(first) = seen.next() else { return range(0, 0) };
    let last = seen.next_back().unwrap_or(first);
    let from = p.rich.utf16(first.range.start);
    range(from, p.rich.utf16(last.range.end) - from)
}
extern "C-unwind" fn lm_each_line(this: Id, _: Sel, r: NSRange, block: Id) {
    let p = page(this);
    let c = container(this);
    let mut i = r.location;
    let mut stop = 0u8;
    while i < r.location + r.length && stop == 0 {
        let (whole, used, g) = p.line(i);
        let invoke = unsafe { *(block as *const usize).add(2) };
        let r = |r: CGRect| obuntu_abi_darwin::guest_call::GuestRect { x: r.origin.x, y: r.origin.y, w: r.size.width, h: r.size.height };
        obuntu_abi_darwin::guest_call::call_c_with_two_rects(invoke, block as u64, [r(whole), r(used)], [c as u64, g.location as u64, g.length as u64, &mut stop as *mut u8 as u64]);
        i = (g.location + g.length).max(i + 1);
    }
}
fn lines_of(p: &Page, r: NSRange) -> std::ops::Range<usize> {
    if r.length == 0 {
        return 0..0;
    }
    p.lines.line_of(p.rich.byte(r.location))..p.lines.line_of(p.rich.byte(r.location + r.length).saturating_sub(1)) + 1
}
extern "C-unwind" fn lm_draw(this: Id, _: Sel, r: NSRange, at: CGPoint) {
    let p = page(this);
    let Some(c) = crate::drawing::context() else { return };
    let lines = lines_of(&p, r);
    c.gstate.fill_color = [0.0, 0.0, 0.0, 1.0];
    p.lines.draw_lines(&p.rich, c, at.x + p.padding, at.y, true, lines);
    crate::rich::draw_attachments(storage(this), &p.rich, &p.lines, at.x + p.padding, at.y, true);
}
extern "C-unwind" fn lm_draw_background(_: Id, _: Sel, _: NSRange, _: CGPoint) {
    // The colours behind text are drawn with it.
}
extern "C-unwind" fn lm_line_height(_: Id, _: Sel, f: Id) -> f64 {
    let (a, d) = obuntu_bridge_cg::typeset::metrics(&crate::rich::font(f));
    a + d
}
extern "C-unwind" fn lm_baseline(_: Id, _: Sel, f: Id) -> f64 {
    obuntu_bridge_cg::typeset::metrics(&crate::rich::font(f)).0
}
/// The empty line after text that ends with a line break.
extern "C-unwind" fn lm_extra(this: Id, _: Sel) -> CGRect {
    let p = page(this);
    match p.lines.lines.last() {
        Some(l) if l.range.is_empty() => CGRect::new(0.0, l.top, if p.width.is_finite() { p.width } else { 0.0 }, l.height),
        _ => CGRect::default(),
    }
}
extern "C-unwind" fn lm_container_for(this: Id, _: Sel, _: usize, out: *mut NSRange) -> Id {
    if !out.is_null() {
        unsafe { *out = range(0, lm_count(this, std::ptr::null())) };
    }
    container(this)
}
extern "C-unwind" fn lm_changed_container(this: Id, _: Sel, _: Id) {
    forget(this);
}
extern "C-unwind" fn lm_view(this: Id, _: Sel) -> Id {
    send(container(this), "textView", &[])
}

// ---------------------------------------------------------------- NSTextContainer

#[derive(Clone, Copy)]
struct Shape {
    size: CGSize,
}
impl Default for Shape {
    fn default() -> Shape {
        Shape { size: CGSize { width: 0.0, height: 0.0 } }
    }
}
extern "C-unwind" fn tc_init(this: Id, _: Sel, size: CGSize) -> Id {
    with::<Shape, _>(this, |s| s.size = size);
    this
}
extern "C-unwind" fn tc_size(this: Id, _: Sel) -> CGSize {
    with::<Shape, _>(this, |s| s.size)
}
pub(crate) fn size_of(c: Id) -> CGSize {
    with::<Shape, _>(c, |s| s.size)
}
pub(crate) fn resize(c: Id, size: CGSize) {
    let old = with::<Shape, _>(c, |s| std::mem::replace(&mut s.size, size));
    let m = props::load(c, "layoutManager") as Id;
    if (old.width - size.width).abs() > 0.01 && !m.is_null() {
        forget(m);
    }
}
extern "C-unwind" fn tc_set_size(this: Id, _: Sel, size: CGSize) {
    resize(this, size);
    let v = send(this, "textView", &[]);
    if !v.is_null() {
        crate::text_view::fit(v);
    }
}
extern "C-unwind" fn tc_set_padding(this: Id, _: Sel, p: f64) {
    props::store(this, "lineFragmentPadding", Kind::Real, p.to_bits());
    let m = props::load(this, "layoutManager") as Id;
    if !m.is_null() {
        forget(m);
    }
}
extern "C-unwind" fn tc_padding(this: Id, _: Sel) -> f64 {
    f64::from_bits(props::load_or(this, "lineFragmentPadding", 5f64.to_bits()))
}

pub fn register() {
    use obuntu_abi_foundation::payload::{override_method, subclass};
    let replace = |c: Id, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    let s = subclass("NSTextStorage", "NSMutableAttributedString");
    props::property(s as *mut _, "delegate", Kind::Assign, None, 0);
    replace(s, &[
        ("replaceCharactersInRange:withString:", ts_replace as P),
        ("setAttributes:range:", ts_set as P),
        ("beginEditing", ts_begin as P),
        ("endEditing", ts_end as P),
        ("edited:range:changeInLength:", ts_edited as P),
        ("processEditing", ts_process as P),
        ("editedMask", ts_mask as P),
        ("editedRange", ts_range as P),
        ("changeInLength", ts_delta as P),
        ("layoutManagers", ts_managers as P),
        ("addLayoutManager:", ts_add_manager as P),
        ("removeLayoutManager:", ts_remove_manager as P),
        ("font", ts_font as P),
        ("setFont:", ts_set_font as P),
        ("foregroundColor", ts_color as P),
        ("setForegroundColor:", ts_set_color as P),
    ]);
    let m = define::<Manager>("NSLayoutManager", "NSObject");
    for (k, kind) in [("textStorage", Kind::Assign), ("delegate", Kind::Assign), ("typesetter", Kind::Strong)] {
        props::property(m as *mut _, k, kind, None, 0);
    }
    for (k, usual) in [("usesFontLeading", 1), ("allowsNonContiguousLayout", 0), ("backgroundLayoutEnabled", 1), ("showsInvisibleCharacters", 0), ("showsControlCharacters", 0), ("usesDefaultHyphenation", 0), ("typesetterBehavior", 0)] {
        props::property(m as *mut _, k, Kind::Int, None, usual);
    }
    replace(m, &[
        ("init", init::<Manager> as P),
        ("textContainers", lm_containers as P),
        ("addTextContainer:", lm_add as P),
        ("insertTextContainer:atIndex:", lm_insert as P),
        ("removeTextContainerAtIndex:", lm_remove as P),
        ("setTextStorage:", lm_set_storage as P),
        ("replaceTextStorage:", lm_replace_storage as P),
        ("attributedString", lm_text as P),
        ("ensureLayoutForTextContainer:", lm_ensure as P),
        ("ensureLayoutForCharacterRange:", lm_ensure as P),
        ("ensureLayoutForGlyphRange:", lm_ensure as P),
        ("ensureLayoutForBoundingRect:inTextContainer:", lm_ensure as P),
        ("ensureGlyphsForCharacterRange:", lm_ensure as P),
        ("ensureGlyphsForGlyphRange:", lm_ensure as P),
        ("invalidateLayoutForCharacterRange:actualCharacterRange:", lm_forget as P),
        ("invalidateGlyphsForCharacterRange:changeInLength:actualCharacterRange:", lm_forget as P),
        ("invalidateDisplayForCharacterRange:", lm_forget as P),
        ("invalidateDisplayForGlyphRange:", lm_forget as P),
        ("textContainerChangedGeometry:", lm_changed_container as P),
        ("usedRectForTextContainer:", lm_used as P),
        ("boundingRectForGlyphRange:inTextContainer:", lm_box as P),
        ("lineFragmentRectForGlyphAtIndex:effectiveRange:", lm_line as P),
        ("lineFragmentUsedRectForGlyphAtIndex:effectiveRange:", lm_line_used as P),
        ("locationForGlyphAtIndex:", lm_location as P),
        ("glyphRangeForTextContainer:", lm_glyphs_of as P),
        ("numberOfGlyphs", lm_count as P),
        ("glyphRangeForCharacterRange:actualCharacterRange:", lm_same_range as P),
        ("characterRangeForGlyphRange:actualGlyphRange:", lm_same_range as P),
        ("characterIndexForGlyphAtIndex:", lm_same_index as P),
        ("glyphIndexForCharacterAtIndex:", lm_same_index as P),
        ("isValidGlyphIndex:", lm_valid as P),
        ("glyphIndexForPoint:inTextContainer:", lm_at as P),
        ("glyphIndexForPoint:inTextContainer:fractionOfDistanceThroughGlyph:", lm_at_part as P),
        ("characterIndexForPoint:inTextContainer:fractionOfDistanceBetweenInsertionPoints:", lm_at_part as P),
        ("glyphRangeForBoundingRect:inTextContainer:", lm_in_box as P),
        ("glyphRangeForBoundingRectWithoutAdditionalLayout:inTextContainer:", lm_in_box as P),
        ("enumerateLineFragmentsForGlyphRange:usingBlock:", lm_each_line as P),
        ("drawGlyphsForGlyphRange:atPoint:", lm_draw as P),
        ("drawBackgroundForGlyphRange:atPoint:", lm_draw_background as P),
        ("defaultLineHeightForFont:", lm_line_height as P),
        ("defaultBaselineOffsetForFont:", lm_baseline as P),
        ("extraLineFragmentRect", lm_extra as P),
        ("extraLineFragmentUsedRect", lm_extra as P),
        ("textContainerForGlyphAtIndex:effectiveRange:", lm_container_for as P),
        ("firstTextView", lm_view as P),
        ("textViewForBeginningOfSelection", lm_view as P),
    ]);
    let c = define::<Shape>("NSTextContainer", "NSObject");
    for (k, kind, usual) in [("layoutManager", Kind::Assign, 0), ("textView", Kind::Assign, 0), ("exclusionPaths", Kind::Copy, 0), ("widthTracksTextView", Kind::Int, 0), ("heightTracksTextView", Kind::Int, 0), ("maximumNumberOfLines", Kind::Int, 0), ("lineBreakMode", Kind::Int, 0)] {
        props::property(c as *mut _, k, kind, None, usual);
    }
    replace(c, &[
        ("init", init::<Shape> as P),
        ("initWithSize:", tc_init as P),
        ("initWithContainerSize:", tc_init as P),
        ("size", tc_size as P),
        ("containerSize", tc_size as P),
        ("setSize:", tc_set_size as P),
        ("setContainerSize:", tc_set_size as P),
        ("lineFragmentPadding", tc_padding as P),
        ("setLineFragmentPadding:", tc_set_padding as P),
    ]);
}
