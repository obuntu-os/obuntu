//! `NSText` and `NSTextView`: text that is read, selected and written, with the keys, the
//! pointer, the clipboard and undo.

use crate::controls::view;
use crate::drawing::{colour, context};
use crate::state::{store, ViewKind, ViewState};
use crate::text_system::{page, range, resize, Page, NOT_FOUND};
use crate::views::{mark_window_of_view_dirty, set_view_frame, view_bounds_rect};
use obuntu_abi_foundation::attributed::NSRange;
use obuntu_abi_foundation::props::{self, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_bridge_cg::{CGPoint, CGRect, CGSize};
use std::sync::Arc;

fn number(o: Id, m: &str) -> usize {
    send(o, m, &[]) as usize
}
fn yes(o: Id, m: &str) -> bool {
    asks(o, m, &[])
}
fn semantic(name: &str) -> [f32; 4] {
    colour(send(class("NSColor"), name, &[]))
}
fn end(r: NSRange) -> usize {
    r.location + r.length
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum By {
    #[default]
    Character,
    Word,
    Paragraph,
}
#[derive(Default)]
struct Editor {
    selected: NSRange,
    /// The end of the selection that stays when it is made larger.
    anchor: usize,
    typing: Held,
    drag: By,
    drag_from: NSRange,
    /// Where across the page the caret keeps to while it goes up and down.
    goal: Option<f64>,
    marked: Option<NSRange>,
    /// What typing goes on to add to, as one thing to undo.
    typed: Held,
    began: bool,
}
fn editor<R>(v: Id, f: impl FnOnce(&mut Editor) -> R) -> R {
    with::<Editor, R>(props::companion::<Editor>(v, "editor"), f)
}
#[derive(Default)]
struct Sizes {
    inset: CGSize,
    least: CGSize,
    most: Option<CGSize>,
}
fn sizes<R>(v: Id, f: impl FnOnce(&mut Sizes) -> R) -> R {
    with::<Sizes, R>(props::companion::<Sizes>(v, "sizes"), f)
}

// ---------------------------------------------------------------- What it is made of

fn container(v: Id) -> Id {
    let there = props::load(v, "textContainer") as Id;
    if !there.is_null() {
        return there;
    }
    let new = |c: &str| objc_autorelease(send(send(class(c), "alloc", &[]), "init", &[]));
    let (s, m, c) = (new("NSTextStorage"), new("NSLayoutManager"), new("NSTextContainer"));
    send(s, "addLayoutManager:", &[m as usize]);
    send(m, "addTextContainer:", &[c as usize]);
    // Views hold on to what they show; the storage to its managers, and they to containers.
    props::store(v, "ownStorage", Kind::Strong, s as u64);
    props::store(c, "widthTracksTextView", Kind::Int, 1);
    adopt(v, c);
    c
}
fn adopt(v: Id, c: Id) {
    let old = props::load(v, "textContainer") as Id;
    if !old.is_null() {
        props::store(old, "textView", Kind::Assign, 0);
    }
    props::store(v, "textContainer", Kind::Strong, c as u64);
    if !c.is_null() {
        props::store(c, "textView", Kind::Assign, v as u64);
        let s = send(send(c, "layoutManager", &[]), "textStorage", &[]);
        props::store(v, "ownStorage", Kind::Strong, s as u64);
        track(v);
    }
}
fn manager(v: Id) -> Id {
    send(container(v), "layoutManager", &[])
}
fn storage(v: Id) -> Id {
    send(manager(v), "textStorage", &[])
}
fn laid_out(v: Id) -> Arc<Page> {
    page(manager(v))
}
fn plain(v: Id) -> String {
    string(send(storage(v), "string", &[])).unwrap_or_default()
}
fn length(v: Id) -> usize {
    number(storage(v), "length")
}
fn inset(v: Id) -> CGSize {
    sizes(v, |s| s.inset)
}
/// Keeps the page as wide as the view, if it follows it.
fn track(v: Id) {
    let c = container(v);
    let (b, i) = (view_bounds_rect(v as usize).size, inset(v));
    let now = crate::text_system::size_of(c);
    let width = if yes(c, "widthTracksTextView") { (b.width - 2.0 * i.width).max(1.0) } else { now.width };
    let height = if yes(c, "heightTracksTextView") { (b.height - 2.0 * i.height).max(1.0) } else { now.height };
    resize(c, CGSize { width, height });
}
/// Makes the view as tall as its text, if it may be, and no smaller than its clip view.
pub(crate) fn fit(v: Id) {
    let Some(s) = view(v) else { return };
    if !yes(v, "isVerticallyResizable") && !yes(v, "isHorizontallyResizable") {
        return mark_window_of_view_dirty(v as usize);
    }
    let (p, i) = (laid_out(v), inset(v));
    let (least, most) = sizes(v, |s| (s.least, s.most));
    let up = view(s.superview as Id)
        .filter(|_| is_a(s.superview as Id, "NSClipView"))
        .map_or(CGSize::default(), |c| {
            let [top, left, bottom, right] = crate::scrolling::insets_of(s.superview as Id);
            CGSize {
                width: (c.frame.size.width - left - right).max(0.0),
                height: (c.frame.size.height - top - bottom).max(0.0),
            }
        });
    let most = most.unwrap_or(CGSize { width: 1e7, height: 1e7 });
    let mut size = s.frame.size;
    if yes(v, "isVerticallyResizable") {
        size.height = (p.lines.height + 2.0 * i.height).max(least.height).max(up.height).min(most.height.max(least.height));
    }
    if yes(v, "isHorizontallyResizable") {
        size.width = (p.lines.width + 2.0 * (p.padding + i.width)).max(least.width).max(up.width).min(most.width.max(least.width));
    } else if up.width > 0.0 && yes(container(v), "widthTracksTextView") {
        size.width = up.width;
    }
    if (size.width - s.frame.size.width).abs() > 0.01 || (size.height - s.frame.size.height).abs() > 0.01 {
        set_view_frame(v, CGRect { origin: s.frame.origin, size });
    }
    mark_window_of_view_dirty(v as usize);
}
/// The text changed under the view: what is selected moves with it.
pub(crate) fn storage_changed(v: Id, characters: bool, r: NSRange, delta: isize) {
    if characters {
        let n = length(v);
        editor(v, |e| {
            let was = r.location + r.length.saturating_add_signed(-delta);
            let moved = |i: usize| if i >= was { i.saturating_add_signed(delta) } else { i.min(end(r)) }.min(n);
            let (a, b) = (moved(e.selected.location), moved(end(e.selected)));
            e.selected = range(a, b.saturating_sub(a));
        });
    }
    fit(v);
}

// ---------------------------------------------------------------- Selecting

/// Selects; one that begins or ends inside a pair or a joined letter takes all of it.
fn select(v: Id, r: NSRange, anchor: usize) {
    let n = length(v);
    let mut new = range(r.location.min(n), r.length.min(n - r.location.min(n)));
    let old = editor(v, |e| e.selected);
    let d = send(v, "delegate", &[]);
    let ask = "textView:willChangeSelectionFromCharacterRange:toCharacterRange:";
    if responds(d, ask) {
        let f: extern "C-unwind" fn(Id, Sel, Id, NSRange, NSRange) -> NSRange = unsafe { std::mem::transmute(method(d, ask)) };
        new = f(d, obuntu_abi_objc::selector::intern_sel(ask), v, old, new);
    }
    editor(v, |e| {
        e.selected = new;
        e.anchor = anchor.min(n);
        if new != old {
            (e.typing, e.typed) = (Held::default(), Held::default());
        }
    });
    if new != old {
        mark_window_of_view_dirty(v as usize);
        tell(v, "NSTextViewDidChangeSelectionNotification", "textViewDidChangeSelection:");
    }
}
fn method(o: Id, m: &str) -> *const std::ffi::c_void {
    obuntu_abi_objc::runtime::class_getMethodImplementation(obuntu_abi_objc::runtime::object_getClass(o), obuntu_abi_objc::selector::intern_sel(m))
}
fn tell(v: Id, name: &str, message: &str) {
    let d = send(v, "delegate", &[]);
    if responds(d, message) {
        let n = send(class("NSNotification"), "notificationWithName:object:", &[text(name) as usize, v as usize]);
        send(d, message, &[n as usize]);
    }
    notify(name, v, NIL);
}
fn caret_to(v: Id, i: usize) {
    select(v, range(i, 0), i);
    show(v, range(i, 0));
}
/// Moves the end of the selection that is not held.
fn extend_to(v: Id, i: usize) {
    let a = editor(v, |e| e.anchor);
    select(v, range(a.min(i), a.abs_diff(i)), a);
    show(v, range(i, 0));
}
fn moving_end(v: Id) -> usize {
    editor(v, |e| if e.anchor == e.selected.location { end(e.selected) } else { e.selected.location })
}
fn show(v: Id, r: NSRange) {
    let (p, i) = (laid_out(v), inset(v));
    let (x, y, h) = p.caret(r.location);
    let b = p.caret(end(r));
    let foot = (b.1 + b.2).max(y + h);
    // Room for the caret on both sides.
    let rect = CGRect::new((x + i.width - 2.0).max(0.0), y + i.height, 5.0, foot - y);
    let f: extern "C-unwind" fn(Id, Sel, CGRect) -> bool = unsafe { std::mem::transmute(method(v, "scrollRectToVisible:")) };
    f(v, obuntu_abi_objc::selector::intern_sel("scrollRectToVisible:"), rect);
}
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '\''
}
/// Characters with where each begins, counted as `NSString` does.
fn characters(t: &str) -> Vec<(usize, char)> {
    let mut n = 0;
    t.chars().map(|c| {
        let at = n;
        n += c.len_utf16();
        (at, c)
    }).collect()
}
fn word_left(t: &str, from: usize) -> usize {
    let c = characters(t);
    let mut i = c.partition_point(|x| x.0 < from);
    while i > 0 && !is_word(c[i - 1].1) {
        i -= 1;
    }
    while i > 0 && is_word(c[i - 1].1) {
        i -= 1;
    }
    c.get(i).map_or(from, |x| x.0)
}
fn word_right(t: &str, from: usize) -> usize {
    let c = characters(t);
    let mut i = c.partition_point(|x| x.0 < from);
    while i < c.len() && !is_word(c[i].1) {
        i += 1;
    }
    while i < c.len() && is_word(c[i].1) {
        i += 1;
    }
    c.get(i).map_or(t.encode_utf16().count(), |x| x.0)
}
/// One character further, with what joins on to it.
fn step(t: &str, from: usize, on: bool) -> usize {
    let c = characters(t);
    let joins = |c: char| matches!(c, '\u{300}'..='\u{36f}' | '\u{fe00}'..='\u{fe0f}' | '\u{200d}' | '\u{20d0}'..='\u{20ff}' | '\u{1f3fb}'..='\u{1f3ff}');
    let i = c.partition_point(|x| x.0 < from);
    let stays = |i: usize| i > 0 && i < c.len() && (joins(c[i].1) || c[i - 1].1 == '\u{200d}' || c[i].1 == '\n' && c[i - 1].1 == '\r');
    if on {
        let mut i = i + 1;
        while stays(i) {
            i += 1;
        }
        c.get(i).map_or(t.encode_utf16().count(), |x| x.0)
    } else {
        let mut i = i.saturating_sub(1);
        while stays(i) {
            i -= 1;
        }
        c.get(i).map_or(0, |x| x.0)
    }
}
fn paragraph_around(t: &str, r: NSRange) -> NSRange {
    let c = characters(t);
    let from = c.iter().take_while(|x| x.0 < r.location).filter(|x| x.1 == '\n').last().map_or(0, |x| x.0 + 1);
    let last = end(r).max(r.location + 1);
    let to = c.iter().find(|x| x.0 + 1 >= last && x.1 == '\n').map_or(t.encode_utf16().count(), |x| x.0 + 1);
    range(from, to.max(from) - from)
}
fn unit_around(v: Id, i: usize, by: By) -> NSRange {
    let t = plain(v);
    match by {
        By::Character => range(i, 0),
        By::Paragraph => paragraph_around(&t, range(i, 0)),
        By::Word => {
            let c = characters(&t);
            let Some(k) = (!c.is_empty()).then(|| c.partition_point(|x| x.0 <= i).saturating_sub(1).min(c.len() - 1)) else { return range(0, 0) };
            let kind = |x: char| if is_word(x) { 0 } else if x == '\n' { 1 } else if x.is_whitespace() { 2 } else { 3 };
            let same = |j: usize| kind(c[j].1) == kind(c[k].1) && kind(c[k].1) != 3;
            let (mut a, mut b) = (k, k + 1);
            while a > 0 && same(a - 1) {
                a -= 1;
            }
            while b < c.len() && same(b) {
                b += 1;
            }
            let stop = c.get(b).map_or(t.encode_utf16().count(), |x| x.0);
            range(c[a].0, stop - c[a].0)
        }
    }
}

// ---------------------------------------------------------------- Writing

/// What new text looks like: as it was told, or like the text before it.
fn typing(v: Id) -> Id {
    let own = editor(v, |e| e.typing.get());
    if !own.is_null() {
        return own;
    }
    let (s, r) = (storage(v), editor(v, |e| e.selected));
    let n = length(v);
    if n > 0 {
        let at = if r.length > 0 { r.location } else { r.location.saturating_sub(1) }.min(n - 1);
        let a = objc_autorelease(send(send(s, "attributesAtIndex:effectiveRange:", &[at, 0]), "mutableCopy", &[]));
        // A picture is not typed on with, nor is a link.
        for k in ["NSAttachment", "NSLink"] {
            send(a, "removeObjectForKey:", &[text(k) as usize]);
        }
        return a;
    }
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    let f = own_font(v);
    send(d, "setObject:forKey:", &[f as usize, text("NSFont") as usize]);
    send(d, "setObject:forKey:", &[own_color(v) as usize, text("NSColor") as usize]);
    let p = props::load(v, "defaultParagraphStyle") as Id;
    let align = props::load_or(v, "ownAlignment", 4);
    if !p.is_null() || align != 4 {
        let p = if p.is_null() { objc_autorelease(send(send(class("NSMutableParagraphStyle"), "alloc", &[]), "init", &[])) } else { objc_autorelease(send(p, "mutableCopy", &[])) };
        if align != 4 {
            send(p, "setAlignment:", &[align as usize]);
        }
        send(d, "setObject:forKey:", &[p as usize, text("NSParagraphStyle") as usize]);
    }
    d
}
fn own_font(v: Id) -> Id {
    let f = props::load(v, "ownFont") as Id;
    if f.is_null() { crate::font::usual() } else { f }
}
fn own_color(v: Id) -> Id {
    let c = props::load(v, "ownColor") as Id;
    if c.is_null() { send(class("NSColor"), "textColor", &[]) } else { c }
}
/// Whether the app lets a change be made.
fn may_change(v: Id, r: NSRange, new: Id) -> bool {
    let d = send(v, "delegate", &[]);
    if !editor(v, |e| std::mem::replace(&mut e.began, true)) {
        if responds(d, "textShouldBeginEditing:") && !asks(d, "textShouldBeginEditing:", &[v as usize]) {
            editor(v, |e| e.began = false);
            return false;
        }
        tell(v, "NSTextDidBeginEditingNotification", "textDidBeginEditing:");
    }
    let m = "textView:shouldChangeTextInRange:replacementString:";
    if !responds(d, m) {
        return true;
    }
    let f: extern "C-unwind" fn(Id, Sel, Id, NSRange, Id) -> bool = unsafe { std::mem::transmute(method(d, m)) };
    f(d, obuntu_abi_objc::selector::intern_sel(m), v, r, new)
}
fn asked(v: Id, r: NSRange, new: Id) -> bool {
    let m = "shouldChangeTextInRange:replacementString:";
    let f: extern "C-unwind" fn(Id, Sel, NSRange, Id) -> bool = unsafe { std::mem::transmute(method(v, m)) };
    f(v, obuntu_abi_objc::selector::intern_sel(m), r, new)
}
/// Changes text as someone writing does: the app may refuse, it can be undone, and the caret
/// comes after it. `goes_on` joins what is typed into one thing to undo.
fn write(v: Id, r: NSRange, new: Id, goes_on: bool) -> bool {
    let n = length(v);
    let r = range(r.location.min(n), r.length.min(n - r.location.min(n)));
    let words = if is_a(new, "NSAttributedString") { send(new, "string", &[]) } else { new };
    if !asked(v, r, words) {
        return false;
    }
    let s = storage(v);
    let new = if is_a(new, "NSAttributedString") {
        if yes(v, "isRichText") { new } else { styled(words, typing(v)) }
    } else {
        styled(new, typing(v))
    };
    let added = number(new, "length");
    remember(v, r, added, goes_on);
    let typing_now = editor(v, |e| e.typing.clone());
    send(s, "replaceCharactersInRange:withAttributedString:", &[r.location, r.length, new as usize]);
    editor(v, |e| e.typed = if goes_on { e.typed.clone() } else { Held::default() });
    let typed = editor(v, |e| e.typed.clone());
    caret_to(v, r.location + added);
    editor(v, |e| (e.typing, e.typed) = (typing_now, typed));
    send(v, "didChangeText", &[]);
    true
}
fn styled(words: Id, attributes: Id) -> Id {
    objc_autorelease(send(send(class("NSAttributedString"), "alloc", &[]), "initWithString:attributes:", &[words as usize, attributes as usize]))
}
/// Keeps what is about to be replaced, for undo.
fn remember(v: Id, r: NSRange, added: usize, goes_on: bool) {
    let undo = send(v, "undoManager", &[]);
    if undo.is_null() || !yes(v, "allowsUndo") {
        return;
    }
    let key = |k: &str| text(k) as usize;
    let whole = |n: usize| send(class("NSNumber"), "numberWithUnsignedInteger:", &[n]) as usize;
    let last = editor(v, |e| e.typed.get());
    if goes_on && !last.is_null() && r.length == 0 && !yes(undo, "isUndoing") && !yes(undo, "isRedoing") {
        let at = |k: &str| number(send(last, "objectForKey:", &[key(k)]), "unsignedIntegerValue");
        if at("at") + at("long") == r.location {
            send(last, "setObject:forKey:", &[whole(at("long") + added), key("long")]);
            return;
        }
    }
    let old = send(storage(v), "attributedSubstringFromRange:", &[r.location, r.length]);
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    for (k, o) in [("at", whole(r.location)), ("long", whole(added)), ("old", old as usize)] {
        send(d, "setObject:forKey:", &[o, key(k)]);
    }
    send(undo, "registerUndoWithTarget:selector:object:", &[v as usize, obuntu_abi_objc::selector::intern_sel("_obuntuPutBack:") as usize, d as usize]);
    if goes_on {
        editor(v, |e| e.typed = Held::new(d));
        send(undo, "setActionName:", &[text("Typing") as usize]);
    }
}
/// What is typed next is a step of its own to undo.
extern "C-unwind" fn tv_break(this: Id, _: Sel) {
    let _old = editor(this, |e| std::mem::take(&mut e.typed));
}
extern "C-unwind" fn tv_goes_on(this: Id, _: Sel) -> bool {
    editor(this, |e| !e.typed.get().is_null())
}
extern "C-unwind" fn tv_put_back(this: Id, _: Sel, d: Id) {
    let of = |k: &str| send(d, "objectForKey:", &[text(k) as usize]);
    let (at, long, old) = (number(of("at"), "unsignedIntegerValue"), number(of("long"), "unsignedIntegerValue"), of("old"));
    let r = range(at, long);
    if end(r) > length(this) || !asked(this, r, send(old, "string", &[])) {
        return;
    }
    let n = number(old, "length");
    remember(this, r, n, false);
    send(storage(this), "replaceCharactersInRange:withAttributedString:", &[at, long, old as usize]);
    select(this, range(at, n), at);
    show(this, range(at + n, 0));
    send(this, "didChangeText", &[]);
}
extern "C-unwind" fn tv_may_change(this: Id, _: Sel, r: NSRange, new: Id) -> bool {
    may_change(this, r, new)
}
extern "C-unwind" fn tv_may_change_ranges(this: Id, _: Sel, ranges: Id, strings: Id) -> bool {
    if !yes(this, "isEditable") {
        return false;
    }
    let d = send(this, "delegate", &[]);
    if !editor(this, |e| std::mem::replace(&mut e.began, true)) {
        if responds(d, "textShouldBeginEditing:") && !asks(d, "textShouldBeginEditing:", &[this as usize]) {
            editor(this, |e| e.began = false);
            return false;
        }
        tell(this, "NSTextDidBeginEditingNotification", "textDidBeginEditing:");
    }
    let plural = "textView:shouldChangeTextInRanges:replacementStrings:";
    if responds(d, plural) {
        return asks(d, plural, &[this as usize, ranges as usize, strings as usize]);
    }
    if ranges.is_null() {
        return true;
    }
    let count = number(ranges, "count");
    let str_count = if strings.is_null() { 0 } else { number(strings, "count") };
    for i in 0..count {
        let val = send(ranges, "objectAtIndex:", &[i]);
        let r: NSRange = if val.is_null() {
            range(0, 0)
        } else {
            let f: extern "C-unwind" fn(Id, Sel) -> NSRange = unsafe { std::mem::transmute(method(val, "rangeValue")) };
            f(val, obuntu_abi_objc::selector::intern_sel("rangeValue"))
        };
        let s = if i < str_count { send(strings, "objectAtIndex:", &[i]) } else { NIL };
        if !may_change(this, r, s) {
            return false;
        }
    }
    true
}
extern "C-unwind" fn tv_changed(this: Id, _: Sel) {
    crate::bindings::typed(this);
    tell(this, "NSTextDidChangeNotification", "textDidChange:");
}
extern "C-unwind" fn tv_insert(this: Id, _: Sel, new: Id, r: NSRange) {
    if !yes(this, "isEditable") {
        return;
    }
    let (selected, marked) = editor(this, |e| (e.selected, e.marked.take()));
    let r = if r.location != NOT_FOUND { r } else { marked.unwrap_or(selected) };
    let one = if is_a(new, "NSAttributedString") { false } else { string(new).is_some_and(|s| s != "\n" && s.chars().count() == 1) };
    write(this, r, new, one);
}
extern "C-unwind" fn tv_insert_plain(this: Id, s: Sel, new: Id) {
    tv_insert(this, s, new, range(NOT_FOUND, 0));
}
fn erase(v: Id, r: NSRange) {
    if yes(v, "isEditable") && r.length > 0 {
        write(v, r, text(""), false);
    }
}
/// Erases what is selected, or from the caret to where `to` says.
fn erase_to(v: Id, to: impl Fn(&str, usize) -> usize) {
    let r = editor(v, |e| e.selected);
    if r.length > 0 {
        return erase(v, r);
    }
    let i = to(&plain(v), r.location);
    erase(v, range(i.min(r.location), i.abs_diff(r.location)));
}

// ---------------------------------------------------------------- Keys

/// Where a line of the page begins and ends.
fn line_ends(v: Id, i: usize) -> (usize, usize) {
    let p = laid_out(v);
    let l = &p.lines.lines;
    let n = p.lines.line_of(p.rich.byte(i));
    l.get(n).map_or((0, 0), |l| (p.rich.utf16(l.range.start), p.rich.utf16(obuntu_bridge_cg::typeset::line_end(&p.rich, l))))
}
fn up_or_down(v: Id, i: usize, lines: isize) -> usize {
    let p = laid_out(v);
    let (x, _, _) = p.caret(i);
    let x = editor(v, |e| *e.goal.get_or_insert(x));
    let n = p.lines.line_of(p.rich.byte(i)) as isize + lines;
    match p.lines.lines.get(n.max(0) as usize) {
        _ if n < 0 => 0,
        None => length(v),
        Some(l) => p.at(CGPoint { x, y: l.top + l.height * 0.5 }),
    }
}
fn page_lines(v: Id) -> isize {
    let seen = crate::scrolling::visible(v).size.height;
    ((seen / 16.0) as isize - 1).max(1)
}
/// Does what a movement key means; `from` is the end that moves.
fn moved(v: Id, how: &str, from: usize) -> Option<usize> {
    let t = || plain(v);
    let lines = match how {
        "moveUp" => -1,
        "moveDown" => 1,
        "pageUp" => -page_lines(v),
        "pageDown" => page_lines(v),
        _ => {
            editor(v, |e| e.goal = None);
            0
        }
    };
    Some(match how {
        "moveUp" | "moveDown" | "pageUp" | "pageDown" => up_or_down(v, from, lines),
        "moveLeft" | "moveBackward" => step(&t(), from, false),
        "moveRight" | "moveForward" => step(&t(), from, true),
        "moveWordLeft" | "moveWordBackward" => word_left(&t(), from),
        "moveWordRight" | "moveWordForward" => word_right(&t(), from),
        "moveToBeginningOfLine" | "moveToLeftEndOfLine" => line_ends(v, from).0,
        "moveToEndOfLine" | "moveToRightEndOfLine" => line_ends(v, from).1,
        "moveToBeginningOfParagraph" | "moveParagraphBackward" => paragraph_around(&t(), range(from, 0)).location,
        "moveToEndOfParagraph" | "moveParagraphForward" => {
            let r = paragraph_around(&t(), range(from, 0));
            if end(r) == length(v) { end(r) } else { end(r).saturating_sub(1) }
        }
        "moveToBeginningOfDocument" => 0,
        "moveToEndOfDocument" => length(v),
        _ => return None,
    })
}
extern "C-unwind" fn tv_move(this: Id, sel: Sel, _: Id) {
    let name = unsafe { std::ffi::CStr::from_ptr(sel) }.to_string_lossy();
    let name = name.trim_end_matches(':');
    let (how, extends) = name.strip_suffix("AndModifySelection").map_or((name, false), |n| (n, true));
    let r = editor(this, |e| e.selected);
    if extends {
        if let Some(i) = moved(this, how, moving_end(this)) {
            extend_to(this, i);
        }
        return;
    }
    // A selection is left at the end the key points to.
    let backward = matches!(how, "moveLeft" | "moveBackward" | "moveUp" | "moveWordLeft" | "moveToBeginningOfLine" | "pageUp" | "moveToLeftEndOfLine");
    let from = if backward { r.location } else { end(r) };
    let to = if r.length > 0 && matches!(how, "moveLeft" | "moveRight" | "moveBackward" | "moveForward") { Some(from) } else { moved(this, how, from) };
    if let Some(i) = to {
        caret_to(this, i);
    }
}
const MOVES: [&str; 40] = [
    "moveUp", "moveDown", "pageUp", "pageDown", "moveLeft", "moveBackward", "moveRight", "moveForward", "moveWordLeft", "moveWordBackward", "moveWordRight", "moveWordForward",
    "moveToBeginningOfLine", "moveToLeftEndOfLine", "moveToEndOfLine", "moveToRightEndOfLine", "moveToBeginningOfParagraph", "moveToEndOfParagraph", "moveToBeginningOfDocument", "moveToEndOfDocument",
    "moveUpAndModifySelection", "moveDownAndModifySelection", "pageUpAndModifySelection", "pageDownAndModifySelection", "moveLeftAndModifySelection", "moveBackwardAndModifySelection", "moveRightAndModifySelection", "moveForwardAndModifySelection",
    "moveWordLeftAndModifySelection", "moveWordBackwardAndModifySelection", "moveWordRightAndModifySelection", "moveWordForwardAndModifySelection", "moveToBeginningOfLineAndModifySelection", "moveToLeftEndOfLineAndModifySelection", "moveToEndOfLineAndModifySelection", "moveToRightEndOfLineAndModifySelection",
    "moveParagraphBackwardAndModifySelection", "moveParagraphForwardAndModifySelection", "moveToBeginningOfDocumentAndModifySelection", "moveToEndOfDocumentAndModifySelection",
];
extern "C-unwind" fn tv_erase(this: Id, sel: Sel, _: Id) {
    let name = unsafe { std::ffi::CStr::from_ptr(sel) }.to_string_lossy();
    match name.as_ref() {
        "deleteBackward:" | "deleteBackwardByDecomposingPreviousCharacter:" => erase_to(this, |t, i| step(t, i, false)),
        "deleteForward:" => erase_to(this, |t, i| step(t, i, true)),
        "deleteWordBackward:" => erase_to(this, word_left),
        "deleteWordForward:" => erase_to(this, word_right),
        "deleteToBeginningOfLine:" | "deleteToBeginningOfParagraph:" => erase_to(this, |_, i| line_ends(this, i).0),
        "deleteToEndOfLine:" | "deleteToEndOfParagraph:" => erase_to(this, |t, i| {
            let e = line_ends(this, i).1;
            // At the end of a line the break after it goes.
            if e == i { step(t, i, true) } else { e }
        }),
        _ => erase(this, editor(this, |e| e.selected)),
    }
}
extern "C-unwind" fn tv_new_line(this: Id, s: Sel, _: Id) {
    tv_insert_plain(this, s, text("\n"));
}
extern "C-unwind" fn tv_tab(this: Id, s: Sel, _: Id) {
    // In a field Tab goes to the next one instead.
    if yes(this, "isFieldEditor") {
        send(send(this, "window", &[]), "selectNextKeyView:", &[0]);
        return;
    }
    tv_insert_plain(this, s, text("\t"));
}
extern "C-unwind" fn tv_command(this: Id, _: Sel, command: Sel) {
    let d = send(this, "delegate", &[]);
    if responds(d, "textView:doCommandBySelector:") && asks(d, "textView:doCommandBySelector:", &[this as usize, command as usize]) {
        return;
    }
    let f: extern "C-unwind" fn(Id, Sel, Sel) = unsafe {
        std::mem::transmute(obuntu_abi_objc::runtime::class_getMethodImplementation(class("NSResponder") as *const _, obuntu_abi_objc::selector::intern_sel("doCommandBySelector:")))
    };
    f(this, obuntu_abi_objc::selector::intern_sel("doCommandBySelector:"), command);
}
extern "C-unwind" fn tv_key(this: Id, _: Sel, event: Id) {
    send(this, "interpretKeyEvents:", &[array(vec![event]) as usize]);
}

// ---------------------------------------------------------------- Pointer

fn place(v: Id, event: Id) -> usize {
    let (p, i) = (crate::indicators::pointer(v, event), inset(v));
    laid_out(v).at(CGPoint { x: p.x - i.width, y: p.y - i.height })
}
fn link_at(v: Id, i: usize) -> Id {
    if i >= length(v) { NIL } else { send(storage(v), "attribute:atIndex:effectiveRange:", &[text("NSLink") as usize, i, 0]) }
}
extern "C-unwind" fn tv_down(this: Id, _: Sel, event: Id) {
    if !yes(this, "isSelectable") && !yes(this, "isEditable") {
        let next = send(this, "nextResponder", &[]);
        if !next.is_null() {
            send(next, "mouseDown:", &[event as usize]);
        }
        return;
    }
    let i = place(this, event);
    const SHIFT: usize = 1 << 17;
    let by = match number(event, "clickCount") {
        0 | 1 => By::Character,
        2 => By::Word,
        _ => By::Paragraph,
    };
    editor(this, |e| (e.goal, e.drag) = (None, by));
    if by == By::Character && number(event, "modifierFlags") & SHIFT != 0 {
        return extend_to(this, i);
    }
    let r = unit_around(this, i, by);
    editor(this, |e| e.drag_from = r);
    select(this, r, r.location);
}
extern "C-unwind" fn tv_drag(this: Id, _: Sel, event: Id) {
    if !yes(this, "isSelectable") && !yes(this, "isEditable") {
        return;
    }
    send(this, "autoscroll:", &[event as usize]);
    let (by, from) = editor(this, |e| (e.drag, e.drag_from));
    let r = unit_around(this, place(this, event), by);
    let (a, b) = (from.location.min(r.location), end(from).max(end(r)));
    select(this, range(a, b - a), if r.location < from.location { end(from) } else { from.location });
}
extern "C-unwind" fn tv_up(this: Id, _: Sel, event: Id) {
    let i = place(this, event);
    let link = link_at(this, i);
    if link.is_null() || number(event, "clickCount") != 1 || editor(this, |e| e.selected.length) > 0 {
        return;
    }
    let d = send(this, "delegate", &[]);
    if responds(d, "textView:clickedOnLink:atIndex:") && asks(d, "textView:clickedOnLink:atIndex:", &[this as usize, link as usize, i]) {
        return;
    }
    let url = if is_a(link, "NSURL") { link } else { send(class("NSURL"), "URLWithString:", &[link as usize]) };
    if !url.is_null() {
        send(send(class("NSWorkspace"), "sharedWorkspace", &[]), "openURL:", &[url as usize]);
    }
}

// ---------------------------------------------------------------- Clipboard

const PLAIN: &str = "public.utf8-plain-text";
fn chosen(v: Id) -> String {
    let r = editor(v, |e| e.selected);
    string(send(send(storage(v), "string", &[]), "substringWithRange:", &[r.location, r.length])).unwrap_or_default()
}
extern "C-unwind" fn tv_copy(this: Id, _: Sel, _: Id) {
    let t = chosen(this);
    // What is typed in secret is not given away.
    if !t.is_empty() && props::load(this, "secure") == 0 {
        let p = send(class("NSPasteboard"), "generalPasteboard", &[]);
        send(p, "clearContents", &[]);
        send(p, "setString:forType:", &[text(&t) as usize, text(PLAIN) as usize]);
    }
}
extern "C-unwind" fn tv_cut(this: Id, s: Sel, from: Id) {
    if yes(this, "isEditable") && props::load(this, "secure") == 0 {
        tv_copy(this, s, from);
        erase(this, editor(this, |e| e.selected));
    }
}
extern "C-unwind" fn tv_paste(this: Id, _: Sel, _: Id) {
    let t = send(send(class("NSPasteboard"), "generalPasteboard", &[]), "stringForType:", &[text(PLAIN) as usize]);
    if yes(this, "isEditable") && !t.is_null() {
        let mut t = string(t).unwrap_or_default().replace("\r\n", "\n");
        if yes(this, "isFieldEditor") {
            t = t.replace('\n', " ");
        }
        write(this, editor(this, |e| e.selected), text(&t), false);
    }
}
extern "C-unwind" fn tv_all(this: Id, _: Sel, _: Id) {
    let n = length(this);
    select(this, range(0, n), 0);
}
extern "C-unwind" fn tv_validate(this: Id, _: Sel, item: Id) -> bool {
    let action = send(item, "action", &[]);
    let name = if action.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(action as *const _) }.to_string_lossy().into_owned() };
    match name.as_str() {
        "copy:" => editor(this, |e| e.selected.length) > 0,
        "cut:" | "delete:" => yes(this, "isEditable") && editor(this, |e| e.selected.length) > 0,
        "paste:" | "pasteAsPlainText:" => yes(this, "isEditable") && !send(send(class("NSPasteboard"), "generalPasteboard", &[]), "stringForType:", &[text(PLAIN) as usize]).is_null(),
        "undo:" => yes(send(this, "undoManager", &[]), "canUndo"),
        "redo:" => yes(send(this, "undoManager", &[]), "canRedo"),
        _ => true,
    }
}
extern "C-unwind" fn tv_undo(this: Id, _: Sel, _: Id) {
    send(send(this, "undoManager", &[]), "undo", &[]);
}
extern "C-unwind" fn tv_redo(this: Id, _: Sel, _: Id) {
    send(send(this, "undoManager", &[]), "redo", &[]);
}
/// The menu of a click with the right button, when the app has none of its own.
extern "C-unwind" fn tv_menu_for(this: Id, _: Sel, _: Id) -> Id {
    let own = send(this, "menu", &[]);
    if !own.is_null() {
        return own;
    }
    let m = objc_autorelease(send(send(class("NSMenu"), "alloc", &[]), "initWithTitle:", &[text("") as usize]));
    for (title, action) in [("Cut", "cut:"), ("Copy", "copy:"), ("Paste", "paste:"), ("Select All", "selectAll:")] {
        let i = send(m, "addItemWithTitle:action:keyEquivalent:", &[text(title) as usize, obuntu_abi_objc::selector::intern_sel(action) as usize, text("") as usize]);
        send(i, "setTarget:", &[this as usize]);
    }
    m
}

// ---------------------------------------------------------------- Drawing

fn is_focused(v: Id) -> bool {
    let w = send(v, "window", &[]);
    !w.is_null() && send(w, "firstResponder", &[]) == v
}
extern "C-unwind" fn tv_draw(this: Id, _: Sel, _: CGRect) {
    let Some(c) = context() else { return };
    let b = view_bounds_rect(this as usize);
    if yes(this, "drawsBackground") {
        let own = props::load(this, "backgroundColor") as Id;
        c.gstate.fill_color = if own.is_null() { semantic("textBackgroundColor") } else { colour(own) };
        c.fill_rect(b);
    }
    let (p, i) = (laid_out(this), inset(this));
    let r = editor(this, |e| e.selected);
    let focused = is_focused(this);
    if r.length > 0 {
        c.gstate.fill_color = semantic(if focused { "selectedTextBackgroundColor" } else { "unemphasizedSelectedTextBackgroundColor" });
        for q in p.boxes(r) {
            c.fill_rect(CGRect::new(q.origin.x + i.width, q.origin.y + i.height, q.size.width, q.size.height));
        }
    }
    let seen = crate::scrolling::visible(this);
    let (top, foot) = (seen.origin.y - i.height, seen.origin.y + seen.size.height - i.height);
    // Only the lines in sight are drawn; a text may have many thousands.
    let lines = &p.lines.lines;
    let first = lines.partition_point(|l| l.top + l.height < top);
    let last = lines.partition_point(|l| l.top <= foot).max(first);
    c.gstate.fill_color = semantic("textColor");
    p.lines.draw_lines(&p.rich, c, i.width + p.padding, i.height, true, first..last);
    crate::rich::draw_attachments(storage(this), &p.rich, &p.lines, i.width + p.padding, i.height, true);
    if length(this) == 0 {
        let hint = props::load(this, "placeholderString") as Id;
        if let Some(t) = string(hint) {
            let f = crate::rich::font(own_font(this));
            obuntu_bridge_cg::CTLine::new(t, f, Some(semantic("placeholderTextColor"))).draw_at(c, i.width + p.padding, i.height + lines.first().map_or(12.0, |l| l.ascent));
        }
    }
    if focused && r.length == 0 && yes(this, "isEditable") {
        let (x, y, h) = p.caret(r.location);
        let own = props::load(this, "insertionPointColor") as Id;
        c.gstate.fill_color = if own.is_null() { semantic("controlAccentColor") } else { colour(own) };
        c.fill_rect(CGRect::new((x + i.width).round(), y + i.height, 1.5, h));
    }
}

// ---------------------------------------------------------------- Its properties

extern "C-unwind" fn tv_init(this: Id, _: Sel, frame: CGRect) -> Id {
    new_state(this, frame);
    sizes(this, |s| s.least = CGSize { width: 0.0, height: frame.size.height });
    container(this);
    this
}
fn new_state(this: Id, frame: CGRect) {
    store().lock().unwrap().views.entry(this as usize).or_insert_with(|| ViewState::new(ViewKind::Plain, frame)).frame = frame;
}
fn init_with_frame(this: Id, frame: CGRect) -> Id {
    let sel = obuntu_abi_objc::selector::intern_sel("initWithFrame:");
    let cls = obuntu_abi_objc::runtime::object_getClass(this as *const _);
    let imp = obuntu_abi_objc::runtime::class_getMethodImplementation(cls, sel);
    let r: Vec<u8> = [frame.origin.x, frame.origin.y, frame.size.width, frame.size.height]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let made = obuntu_abi_foundation::invocation::call_typed(
        this,
        sel,
        imp,
        b"@@:{CGRect={CGPoint=dd}{CGSize=dd}}",
        &[r],
    );
    u64::from_le_bytes(made.try_into().unwrap_or_default()) as Id
}
extern "C-unwind" fn tv_init_plain(this: Id, _: Sel) -> Id {
    init_with_frame(this, CGRect::default())
}
extern "C-unwind" fn tv_init_container(this: Id, _: Sel, frame: CGRect, c: Id) -> Id {
    new_state(this, frame);
    if !c.is_null() {
        adopt(this, c);
    }
    this
}
extern "C-unwind" fn tv_flipped(_: Id, _: Sel) -> bool {
    true
}
extern "C-unwind" fn tv_focusable(this: Id, _: Sel) -> bool {
    yes(this, "isSelectable") || yes(this, "isEditable")
}
extern "C-unwind" fn tv_focus(this: Id, _: Sel) -> bool {
    mark_window_of_view_dirty(this as usize);
    true
}
extern "C-unwind" fn tv_leave(this: Id, _: Sel) -> bool {
    let d = send(this, "delegate", &[]);
    if responds(d, "textShouldEndEditing:") && !asks(d, "textShouldEndEditing:", &[this as usize]) {
        return false;
    }
    if editor(this, |e| std::mem::take(&mut e.began)) {
        tell(this, "NSTextDidEndEditingNotification", "textDidEndEditing:");
    }
    editor(this, |e| (e.typed, e.goal) = (Held::default(), None));
    crate::field_editor::left(this);
    mark_window_of_view_dirty(this as usize);
    true
}
extern "C-unwind" fn tv_string(this: Id, _: Sel) -> Id {
    send(storage(this), "string", &[])
}
extern "C-unwind" fn tv_set_string(this: Id, _: Sel, s: Id) {
    let n = length(this);
    let a = {
        // Told what to say, the view says it as its text looks, whatever is typed.
        editor(this, |e| (e.typing, e.typed, e.marked) = (Held::default(), Held::default(), None));
        typing(this)
    };
    let new = styled(if s.is_null() { text("") } else { s }, a);
    send(storage(this), "replaceCharactersInRange:withAttributedString:", &[0, n, new as usize]);
    let n = length(this);
    select(this, range(n, 0), n);
}
extern "C-unwind" fn tv_replace(this: Id, _: Sel, r: NSRange, s: Id) {
    let new = styled(s, if r.length > 0 { send(storage(this), "attributesAtIndex:effectiveRange:", &[r.location, 0]) } else { typing(this) });
    send(storage(this), "replaceCharactersInRange:withAttributedString:", &[r.location, r.length, new as usize]);
}
extern "C-unwind" fn tv_container(this: Id, _: Sel) -> Id {
    container(this)
}
extern "C-unwind" fn tv_set_container(this: Id, _: Sel, c: Id) {
    adopt(this, c);
}
extern "C-unwind" fn tv_manager(this: Id, _: Sel) -> Id {
    manager(this)
}
extern "C-unwind" fn tv_storage(this: Id, _: Sel) -> Id {
    storage(this)
}
extern "C-unwind" fn tv_selected(this: Id, _: Sel) -> NSRange {
    editor(this, |e| e.selected)
}
extern "C-unwind" fn tv_select(this: Id, _: Sel, r: NSRange) {
    select(this, r, r.location);
}
extern "C-unwind" fn tv_select_more(this: Id, _: Sel, r: NSRange, _affinity: usize, _still: bool) {
    select(this, r, r.location);
}
extern "C-unwind" fn tv_ranges(this: Id, _: Sel) -> Id {
    let r = editor(this, |e| e.selected);
    array(vec![send(class("NSValue"), "valueWithRange:", &[r.location, r.length])])
}
extern "C-unwind" fn tv_select_ranges(this: Id, _: Sel, all: Id) {
    if let Some(&v) = list(all).first() {
        let f: extern "C-unwind" fn(Id, Sel) -> NSRange = unsafe { std::mem::transmute(method(v, "rangeValue")) };
        let r = f(v, obuntu_abi_objc::selector::intern_sel("rangeValue"));
        select(this, r, r.location);
    }
}
extern "C-unwind" fn tv_typing(this: Id, _: Sel) -> Id {
    typing(this)
}
extern "C-unwind" fn tv_set_typing(this: Id, _: Sel, a: Id) {
    let a = Held::new(objc_autorelease(send(a, "copy", &[])));
    editor(this, |e| e.typing = a);
}
fn over_all(v: Id, name: &str, o: Id) {
    let n = length(v);
    if n > 0 && !o.is_null() {
        let d = send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[o as usize, text(name) as usize]);
        send(storage(v), "addAttributes:range:", &[d as usize, 0, n]);
    }
    editor(v, |e| e.typing = Held::default());
}
extern "C-unwind" fn tv_font(this: Id, _: Sel) -> Id {
    if length(this) > 0 { send(storage(this), "attribute:atIndex:effectiveRange:", &[text("NSFont") as usize, 0, 0]) } else { own_font(this) }
}
extern "C-unwind" fn tv_set_font(this: Id, _: Sel, f: Id) {
    props::store(this, "ownFont", Kind::Strong, f as u64);
    over_all(this, "NSFont", f);
}
extern "C-unwind" fn tv_color(this: Id, _: Sel) -> Id {
    own_color(this)
}
extern "C-unwind" fn tv_set_color(this: Id, _: Sel, c: Id) {
    props::store(this, "ownColor", Kind::Strong, c as u64);
    over_all(this, "NSColor", c);
}
fn over_range(v: Id, name: &str, o: Id, r: NSRange) {
    if o.is_null() {
        send(storage(v), "removeAttribute:range:", &[text(name) as usize, r.location, r.length]);
    } else {
        let d = send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[o as usize, text(name) as usize]);
        send(storage(v), "addAttributes:range:", &[d as usize, r.location, r.length]);
    }
}
extern "C-unwind" fn tv_set_font_in(this: Id, _: Sel, f: Id, r: NSRange) {
    over_range(this, "NSFont", f, r);
}
extern "C-unwind" fn tv_set_color_in(this: Id, _: Sel, c: Id, r: NSRange) {
    over_range(this, "NSColor", c, r);
}
extern "C-unwind" fn tv_alignment(this: Id, _: Sel) -> usize {
    props::load_or(this, "ownAlignment", 4) as usize
}
extern "C-unwind" fn tv_set_alignment(this: Id, _: Sel, a: usize) {
    props::store(this, "ownAlignment", Kind::Int, a as u64);
    let p = objc_autorelease(send(send(class("NSMutableParagraphStyle"), "alloc", &[]), "init", &[]));
    send(p, "setAlignment:", &[a]);
    over_all(this, "NSParagraphStyle", p);
}
extern "C-unwind" fn tv_inset(this: Id, _: Sel) -> CGSize {
    inset(this)
}
extern "C-unwind" fn tv_set_inset(this: Id, _: Sel, s: CGSize) {
    sizes(this, |x| x.inset = s);
    track(this);
    fit(this);
}
extern "C-unwind" fn tv_origin(this: Id, _: Sel) -> CGPoint {
    let i = inset(this);
    CGPoint { x: i.width, y: i.height }
}
extern "C-unwind" fn tv_least(this: Id, _: Sel) -> CGSize {
    sizes(this, |s| s.least)
}
pub(crate) fn set_least(v: Id, s: CGSize) {
    sizes(v, |x| x.least = s);
}
extern "C-unwind" fn tv_set_least(this: Id, _: Sel, v: CGSize) {
    sizes(this, |s| s.least = v);
}
extern "C-unwind" fn tv_most(this: Id, _: Sel) -> CGSize {
    sizes(this, |s| s.most.unwrap_or(CGSize { width: 1e7, height: 1e7 }))
}
extern "C-unwind" fn tv_set_most(this: Id, _: Sel, v: CGSize) {
    sizes(this, |s| s.most = Some(v));
}
extern "C-unwind" fn tv_fit(this: Id, _: Sel) {
    fit(this);
}
extern "C-unwind" fn tv_layout(this: Id, _: Sel) {
    track(this);
    fit(this);
}
extern "C-unwind" fn tv_show(this: Id, _: Sel, r: NSRange) {
    show(this, r);
}
extern "C-unwind" fn tv_index(this: Id, _: Sel, p: CGPoint) -> usize {
    let i = inset(this);
    laid_out(this).at(CGPoint { x: p.x - i.width, y: p.y - i.height })
}
extern "C-unwind" fn tv_marked(this: Id, _: Sel) -> NSRange {
    editor(this, |e| e.marked.unwrap_or(range(NOT_FOUND, 0)))
}
extern "C-unwind" fn tv_has_marked(this: Id, _: Sel) -> bool {
    editor(this, |e| e.marked.is_some())
}
extern "C-unwind" fn tv_mark(this: Id, _: Sel, new: Id, within: NSRange, instead: NSRange) {
    let (selected, marked) = editor(this, |e| (e.selected, e.marked));
    let r = if instead.location != NOT_FOUND { instead } else { marked.unwrap_or(selected) };
    let words = if is_a(new, "NSAttributedString") { send(new, "string", &[]) } else { new };
    if write(this, r, words, false) {
        let n = number(words, "length");
        select(this, range(r.location + within.location.min(n), within.length), r.location);
        editor(this, |e| e.marked = (n > 0).then_some(range(r.location, n)));
    }
}
extern "C-unwind" fn tv_unmark(this: Id, _: Sel) {
    editor(this, |e| e.marked = None);
}
extern "C-unwind" fn tv_part(this: Id, _: Sel, r: NSRange, out: *mut NSRange) -> Id {
    let n = length(this);
    if r.location > n {
        return NIL;
    }
    let r = range(r.location, r.length.min(n - r.location));
    if !out.is_null() {
        unsafe { *out = r };
    }
    send(storage(this), "attributedSubstringFromRange:", &[r.location, r.length])
}
extern "C-unwind" fn r_undo(this: Id, _: Sel) -> Id {
    if is_a(this, "NSWindow") {
        let d = send(this, "delegate", &[]);
        if responds(d, "windowWillReturnUndoManager:") {
            let u = send(d, "windowWillReturnUndoManager:", &[this as usize]);
            if !u.is_null() {
                return u;
            }
        }
        let of_document = send(crate::documents::of_window(this), "undoManager", &[]);
        if !of_document.is_null() {
            return of_document;
        }
        let own = props::load(this, "undoManager") as Id;
        if !own.is_null() {
            return own;
        }
        let new = objc_autorelease(send(send(class("NSUndoManager"), "alloc", &[]), "init", &[]));
        props::store(this, "undoManager", Kind::Strong, new as u64);
        return new;
    }
    if is_a(this, "NSTextView") {
        let d = send(this, "delegate", &[]);
        if responds(d, "undoManagerForTextView:") {
            return send(d, "undoManagerForTextView:", &[this as usize]);
        }
    }
    let next = send(this, "nextResponder", &[]);
    if next.is_null() { NIL } else { send(next, "undoManager", &[]) }
}
/// A text view that scrolls, made as most are.
extern "C-unwind" fn tv_scrollable(cls: Id, _: Sel) -> Id {
    let target = if cls.is_null() { class("NSTextView") } else { cls };
    let s = objc_autorelease(send(send(class("NSScrollView"), "alloc", &[]), "init", &[]));
    let v = objc_autorelease(init_with_frame(send(target, "alloc", &[]), CGRect::default()));
    props::store(v, "verticallyResizable", Kind::Int, 1);
    const WIDTH: usize = 2;
    send(v, "setAutoresizingMask:", &[WIDTH]);
    send(s, "setHasVerticalScroller:", &[1]);
    send(s, "setDocumentView:", &[v as usize]);
    // It begins as wide as its room, and grows and shrinks with it.
    let room = view(send(s, "contentView", &[])).map_or(CGSize::default(), |c| c.frame.size);
    set_view_frame(v, CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: room });
    s
}

/// The text of a text view in an interface file is in the objects behind it.
pub(crate) fn from_nib(archive: &crate::nib::NibArchive<'_>, known: &std::collections::HashMap<usize, Id>) {
    for (&i, &v) in known.iter().filter(|(_, v)| is_a(**v, "NSTextView")) {
        let find = |i: usize, k: &str| archive.resolve_obj_field(i, k);
        let c = find(i, "NSTextContainer");
        let s = c.and_then(|c| find(c, "NSLayoutManager")).and_then(|m| find(m, "NSTextStorage"));
        let shared = find(i, "NSSharedData");
        // `NSTextViewSharedData` flags: editable, selectable, rich, …, draws its background.
        let flags = shared.and_then(|s| archive.resolve_int_field(s, "NSFlags")).unwrap_or(0x3);
        for (k, bit) in [("editable", 0), ("selectable", 1), ("richText", 2), ("fieldEditor", 4), ("drawsBackground", 11), ("allowsUndo", 10)] {
            props::store(v, k, Kind::Int, (flags >> bit & 1) as u64);
        }
        let tv = archive.resolve_int_field(i, "NSTVFlags").unwrap_or(6);
        props::store(v, "horizontallyResizable", Kind::Int, (tv & 1) as u64);
        props::store(v, "verticallyResizable", Kind::Int, (tv >> 1 & 1) as u64);
        container(v);
        track(v);
        if let Some(t) = s.and_then(|s| archive.resolve_string_field(s, "NSString")).filter(|t| !t.is_empty()) {
            send(v, "setString:", &[text(&t) as usize]);
        }
    }
}

pub fn register() {
    use obuntu_abi_foundation::payload::{override_class_method, override_method};
    let replace = |c: Id, list: &[(&str, P)]| list.iter().for_each(|&(s, f)| override_method(c as *mut _, s, f));
    replace(class("NSResponder"), &[("undoManager", r_undo as P)]);
    let t = class("NSText");
    let v = class("NSTextView");
    for (k, usual) in [("editable", true), ("selectable", true), ("richText", true), ("fieldEditor", false), ("horizontallyResizable", false), ("verticallyResizable", true), ("rulerVisible", false)] {
        props::bool_is_properties(t as *mut _, &[(k, usual)]);
    }
    for k in ["continuousSpellCheckingEnabled", "grammarCheckingEnabled", "automaticQuoteSubstitutionEnabled", "automaticDashSubstitutionEnabled", "automaticTextReplacementEnabled", "automaticSpellingCorrectionEnabled", "automaticLinkDetectionEnabled", "automaticDataDetectionEnabled", "automaticTextCompletionEnabled", "incrementalSearchingEnabled"] {
        props::bool_is_properties(v as *mut _, &[(k, false)]);
    }
    for (k, usual) in [("drawsBackground", 1), ("usesFontPanel", 1), ("usesRuler", 0), ("importsGraphics", 0), ("allowsUndo", 0), ("smartInsertDeleteEnabled", 0), ("usesFindBar", 0), ("usesFindPanel", 0), ("usesInspectorBar", 0), ("enabledTextCheckingTypes", 0), ("allowsImageEditing", 0), ("displaysLinkToolTips", 1), ("usesAdaptiveColorMappingForDarkAppearance", 0), ("acceptsGlyphInfo", 0), ("layoutOrientation", 0), ("selectionGranularity", 0), ("baseWritingDirection", u64::MAX), ("writingToolsBehavior", 0), ("inlinePredictionType", 0)] {
        props::property(v as *mut _, k, Kind::Int, None, usual);
    }
    props::property(v as *mut _, "delegate", Kind::Assign, None, 0);
    for k in ["backgroundColor", "insertionPointColor", "defaultParagraphStyle", "selectedTextAttributes", "linkTextAttributes", "markedTextAttributes"] {
        props::property(v as *mut _, k, Kind::Strong, None, 0);
    }
    props::property(v as *mut _, "placeholderString", Kind::Copy, None, 0);
    for m in MOVES {
        override_method(v as *mut _, &format!("{m}:"), tv_move as P);
    }
    for m in ["deleteBackward:", "deleteForward:", "deleteWordBackward:", "deleteWordForward:", "deleteToBeginningOfLine:", "deleteToEndOfLine:", "deleteToBeginningOfParagraph:", "deleteToEndOfParagraph:", "deleteBackwardByDecomposingPreviousCharacter:", "delete:"] {
        override_method(v as *mut _, m, tv_erase as P);
    }
    override_class_method(v as *mut _, "scrollableTextView", tv_scrollable as P);
    override_class_method(v as *mut _, "scrollableDocumentContentTextView", tv_scrollable as P);
    override_class_method(v as *mut _, "scrollablePlainDocumentContentTextView", tv_scrollable as P);
    replace(v, &[
        ("init", tv_init_plain as P),
        ("initWithFrame:", tv_init as P),
        ("initWithFrame:textContainer:", tv_init_container as P),
        ("isFlipped", tv_flipped as P),
        ("drawRect:", tv_draw as P),
        ("layout", tv_layout as P),
        ("acceptsFirstResponder", tv_focusable as P),
        ("becomeFirstResponder", tv_focus as P),
        ("resignFirstResponder", tv_leave as P),
        ("textContainer", tv_container as P),
        ("setTextContainer:", tv_set_container as P),
        ("replaceTextContainer:", tv_set_container as P),
        ("layoutManager", tv_manager as P),
        ("textStorage", tv_storage as P),
        ("string", tv_string as P),
        ("setString:", tv_set_string as P),
        ("replaceCharactersInRange:withString:", tv_replace as P),
        ("attributedString", tv_storage as P),
        ("selectedRange", tv_selected as P),
        ("setSelectedRange:", tv_select as P),
        ("setSelectedRange:affinity:stillSelecting:", tv_select_more as P),
        ("selectedRanges", tv_ranges as P),
        ("setSelectedRanges:", tv_select_ranges as P),
        ("setSelectedRanges:affinity:stillSelecting:", tv_select_ranges as P),
        ("typingAttributes", tv_typing as P),
        ("setTypingAttributes:", tv_set_typing as P),
        ("font", tv_font as P),
        ("setFont:", tv_set_font as P),
        ("setFont:range:", tv_set_font_in as P),
        ("textColor", tv_color as P),
        ("setTextColor:", tv_set_color as P),
        ("setTextColor:range:", tv_set_color_in as P),
        ("alignment", tv_alignment as P),
        ("setAlignment:", tv_set_alignment as P),
        ("textContainerInset", tv_inset as P),
        ("setTextContainerInset:", tv_set_inset as P),
        ("textContainerOrigin", tv_origin as P),
        ("minSize", tv_least as P),
        ("setMinSize:", tv_set_least as P),
        ("maxSize", tv_most as P),
        ("setMaxSize:", tv_set_most as P),
        ("sizeToFit", tv_fit as P),
        ("scrollRangeToVisible:", tv_show as P),
        ("characterIndexForInsertionAtPoint:", tv_index as P),
        ("shouldChangeTextInRange:replacementString:", tv_may_change as P),
        ("shouldChangeTextInRanges:replacementStrings:", tv_may_change_ranges as P),
        ("didChangeText", tv_changed as P),
        ("insertText:replacementRange:", tv_insert as P),
        ("insertText:", tv_insert_plain as P),
        ("insertNewline:", tv_new_line as P),
        ("insertLineBreak:", tv_new_line as P),
        ("insertNewlineIgnoringFieldEditor:", tv_new_line as P),
        ("insertTab:", tv_tab as P),
        ("breakUndoCoalescing", tv_break as P),
        ("isCoalescingUndo", tv_goes_on as P),
        ("_obuntuPutBack:", tv_put_back as P),
        ("doCommandBySelector:", tv_command as P),
        ("keyDown:", tv_key as P),
        ("mouseDown:", tv_down as P),
        ("mouseDragged:", tv_drag as P),
        ("mouseUp:", tv_up as P),
        ("menuForEvent:", tv_menu_for as P),
        ("copy:", tv_copy as P),
        ("cut:", tv_cut as P),
        ("paste:", tv_paste as P),
        ("pasteAsPlainText:", tv_paste as P),
        ("selectAll:", tv_all as P),
        ("undo:", tv_undo as P),
        ("redo:", tv_redo as P),
        ("validateMenuItem:", tv_validate as P),
        ("validateUserInterfaceItem:", tv_validate as P),
        ("markedRange", tv_marked as P),
        ("hasMarkedText", tv_has_marked as P),
        ("setMarkedText:selectedRange:replacementRange:", tv_mark as P),
        ("unmarkText", tv_unmark as P),
        ("attributedSubstringForProposedRange:actualRange:", tv_part as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new() -> Id {
        crate::init_appkit_classes();
        let v = tv_init(send(class("NSTextView"), "alloc", &[]), std::ptr::null(), CGRect::new(0.0, 0.0, 200.0, 100.0));
        let win = crate::window::create_window("text", 200, 100);
        send(send(win, "contentView", &[]), "addSubview:", &[v as usize]);
        send(v, "setAllowsUndo:", &[1]);
        v
    }
    fn does(v: Id, commands: &[&str]) {
        for c in commands {
            match c.strip_prefix('=') {
                Some(t) => t.chars().for_each(|c| {
                    send(v, "insertText:", &[text(&c.to_string()) as usize]);
                }),
                None => {
                    send(v, "doCommandBySelector:", &[obuntu_abi_objc::selector::intern_sel(c) as usize]);
                }
            }
        }
    }
    fn at(v: Id) -> (usize, usize) {
        let r = editor(v, |e| e.selected);
        (r.location, r.length)
    }

    #[test]
    fn text_is_written_moved_through_and_erased() {
        let v = new();
        does(v, &["=Hello big world"]);
        assert_eq!((plain(v).as_str(), at(v)), ("Hello big world", (15, 0)));
        does(v, &["moveWordLeft:", "moveLeft:", "deleteWordBackward:"]);
        assert_eq!((plain(v).as_str(), at(v)), ("Hello  world", (6, 0)));
        does(v, &["deleteForward:", "moveToBeginningOfLine:", "moveWordRightAndModifySelection:"]);
        assert_eq!((plain(v).as_str(), at(v)), ("Hello world", (0, 5)));
        does(v, &["=Bye", "insertNewline:", "=x\u{1f44d}\u{1f3fd}", "deleteBackward:"]);
        assert_eq!(plain(v), "Bye\nx world", "a joined picture goes as one");
        does(v, &["moveUp:", "moveToEndOfDocument:", "moveUp:"]);
        assert_eq!(at(v), (3, 0), "a shorter line is left at its end");
        does(v, &["moveDown:"]);
        assert_eq!(at(v), (11, 0), "and the caret comes back to where it was across");
    }

    #[test]
    fn what_was_typed_is_undone_as_one() {
        let v = new();
        let undo = send(v, "undoManager", &[]);
        send(undo, "setGroupsByEvent:", &[0]);
        let grouped = |f: &dyn Fn()| {
            send(undo, "beginUndoGrouping", &[]);
            f();
            send(undo, "endUndoGrouping", &[]);
        };
        grouped(&|| does(v, &["=abc"]));
        grouped(&|| does(v, &["selectAll:", "=Z"]));
        assert_eq!(plain(v), "Z");
        send(undo, "undo", &[]);
        assert_eq!((plain(v).as_str(), at(v)), ("abc", (0, 3)));
        send(undo, "undo", &[]);
        assert_eq!(plain(v), "");
        send(undo, "redo", &[]);
        assert_eq!(plain(v), "abc");
    }

    #[test]
    fn words_and_paragraphs_are_chosen_whole() {
        let v = new();
        send(v, "setString:", &[text("one two\nthree") as usize]);
        assert_eq!((at(v), unit_around(v, 5, By::Word), unit_around(v, 9, By::Paragraph)), ((13, 0), range(4, 3), range(8, 5)));
        assert_eq!(unit_around(v, 2, By::Paragraph), range(0, 8));
        send(v, "selectAll:", &[0]);
        send(v, "copy:", &[0]);
        does(v, &["moveToEndOfDocument:"]);
        send(v, "paste:", &[0]);
        assert_eq!(plain(v), "one two\nthreeone two\nthree");
    }

    #[test]
    fn text_without_a_font_is_of_the_usual_size() {
        let _key = crate::KEY_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        crate::init_appkit_classes();
        let v = send(class("NSTextView"), "new", &[]);
        for junk in [6.0, 40.0] {
            // What another call left where numbers with fractions go.
            std::hint::black_box(junk * std::hint::black_box(1.0));
            assert_eq!(asks_real(tv_font(v, std::ptr::null()), "pointSize"), 12.0);
        }
    }

    #[test]
    fn should_change_text_in_ranges_respects_editable() {
        let v = new();
        send(v, "setString:", &[text("hello world") as usize]);
        let r = send(class("NSValue"), "valueWithRange:", &[6, 5]);
        let ranges = array(vec![r]);
        let strings = array(vec![text("obuntu")]);
        assert!(asks(v, "shouldChangeTextInRanges:replacementStrings:", &[ranges as usize, strings as usize]));
        send(v, "setEditable:", &[0]);
        assert!(!asks(v, "shouldChangeTextInRanges:replacementStrings:", &[ranges as usize, strings as usize]));
    }
}
