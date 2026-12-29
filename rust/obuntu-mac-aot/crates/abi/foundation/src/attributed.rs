//! `NSAttributedString` and `NSMutableAttributedString`: text with attributes over ranges of
//! it. Everything but the primitives goes through them, so that classes of an app's own,
//! which only have those, work too.

use crate::extras::raise;
use crate::support::*;
use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};
use obuntu_abi_objc::selector::intern_sel;

#[derive(Clone, Default)]
struct Attributed {
    text: Vec<u16>,
    /// Where each run ends, and its attributes; the last ends with the text.
    runs: Vec<(usize, Held)>,
    /// The text as a string, until it changes.
    string: Option<Held>,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct NSRange {
    pub location: usize,
    pub length: usize,
}
impl NSRange {
    fn end(self) -> usize {
        self.location.saturating_add(self.length)
    }
}

fn utf16(s: Id) -> Vec<u16> {
    string(s).unwrap_or_default().encode_utf16().collect()
}
fn empty() -> Id {
    send(class("NSDictionary"), "dictionary", &[])
}
fn same_attributes(a: Id, b: Id) -> bool {
    a == b || !a.is_null() && !b.is_null() && asks(a, "isEqualToDictionary:", &[b as usize])
}
impl Attributed {
    fn new(text: Vec<u16>, attributes: Id) -> Attributed {
        let runs = if text.is_empty() { Vec::new() } else { vec![(text.len(), frozen(attributes))] };
        Attributed { text, runs, string: None }
    }
    /// The run a character is in: its number, and where it begins.
    fn run(&self, at: usize) -> Option<(usize, usize)> {
        let i = self.runs.partition_point(|r| r.0 <= at);
        (i < self.runs.len()).then(|| (i, if i == 0 { 0 } else { self.runs[i - 1].0 }))
    }
    /// Makes a run end at `at`, and says which one begins there.
    fn split(&mut self, at: usize) -> usize {
        match self.run(at) {
            Some((i, start)) if start < at => {
                let a = self.runs[i].1.clone();
                self.runs.insert(i, (at, a));
                i + 1
            }
            Some((i, _)) => i,
            None => self.runs.len(),
        }
    }
    fn join(&mut self) {
        let mut out: Vec<(usize, Held)> = Vec::with_capacity(self.runs.len());
        let mut from = 0;
        for (end, a) in std::mem::take(&mut self.runs) {
            if end == from {
                continue;
            }
            from = end;
            match out.last_mut() {
                Some(l) if same_attributes(l.1.get(), a.get()) => l.0 = end,
                _ => out.push((end, a)),
            }
        }
        self.runs = out;
    }
    fn set(&mut self, r: NSRange, attributes: Id) {
        if r.length == 0 {
            return;
        }
        let (a, b) = (self.split(r.location), self.split(r.end()));
        self.runs.splice(a..b, [(r.end(), frozen(attributes))]);
        self.join();
    }
    /// New text has the attributes of the first character it replaces, or of the one before.
    fn replace(&mut self, r: NSRange, new: &[u16]) {
        let from = if r.length > 0 { r.location } else { r.location.saturating_sub(1) };
        let kept = self.run(from).map_or_else(Held::default, |(i, _)| self.runs[i].1.clone());
        let (a, b) = (self.split(r.location), self.split(r.end()));
        let shift = |e: usize| e - r.length + new.len();
        self.runs.drain(a..b);
        self.runs[a..].iter_mut().for_each(|x| x.0 = shift(x.0));
        if !new.is_empty() {
            self.runs.insert(a, (r.location + new.len(), kept));
        }
        self.text.splice(r.location..r.end(), new.iter().copied());
        self.string = None;
        self.join();
    }
}
/// Attributes as they are now: a dictionary that can change is copied.
fn frozen(attributes: Id) -> Held {
    let a = if attributes.is_null() { empty() } else { objc_autorelease(send(attributes, "copy", &[])) };
    Held::new(a)
}
fn state<R>(this: Id, f: impl FnOnce(&mut Attributed) -> R) -> R {
    with::<Attributed, R>(this, f)
}
fn length(this: Id) -> usize {
    send(this, "length", &[]) as usize
}
fn check(this: Id, r: NSRange, what: &str) {
    if r.end() > length(this) {
        raise("NSRangeException", &format!("-[{} {what}]: Out of bounds", crate::payload::class_name_of(this)));
    }
}
/// Attributes at a character, and the run it is in, from whatever class it is of.
fn at(this: Id, i: usize) -> (Id, NSRange) {
    let mut r = NSRange::default();
    let a = send(this, "attributesAtIndex:effectiveRange:", &[i, &mut r as *mut NSRange as usize]);
    (a, if r.length == 0 { NSRange { location: i, length: 1 } } else { r })
}
/// The runs within a range, with their attributes.
fn runs(this: Id, r: NSRange) -> Vec<(NSRange, Id)> {
    let (mut out, mut i) = (Vec::new(), r.location);
    while i < r.end() {
        let (a, run) = at(this, i);
        let end = run.end().min(r.end()).max(i + 1);
        out.push((NSRange { location: i, length: end - i }, a));
        i = end;
    }
    out
}
/// All of another string: its text and its runs.
fn copied(other: Id) -> Attributed {
    if other.is_null() {
        return Attributed::default();
    }
    let sel = intern_sel("attributesAtIndex:effectiveRange:");
    if class_getMethodImplementation(object_getClass(other), sel) as usize == as_at as *const () as usize {
        return state(other, |s| s.clone());
    }
    let text = utf16(send(other, "string", &[]));
    let runs = runs(other, NSRange { location: 0, length: text.len() }).into_iter().map(|(r, a)| (r.end(), frozen(a))).collect();
    Attributed { text, runs, string: None }
}

extern "C-unwind" fn as_init_string(this: Id, _: Sel, s: Id) -> Id {
    as_init(this, std::ptr::null(), s, NIL)
}
extern "C-unwind" fn as_init(this: Id, _: Sel, s: Id, attributes: Id) -> Id {
    let new = Attributed::new(utf16(s), attributes);
    state(this, |x| *x = new);
    this
}
extern "C-unwind" fn as_init_from(this: Id, _: Sel, other: Id) -> Id {
    let new = copied(other);
    state(this, |x| *x = new);
    this
}
extern "C-unwind" fn as_string(this: Id, _: Sel) -> Id {
    let (known, text_) = state(this, |s| (s.string.as_ref().map(Held::get), if s.string.is_some() { Vec::new() } else { s.text.clone() }));
    if let Some(s) = known {
        return s;
    }
    let new = text(&String::from_utf16_lossy(&text_));
    state(this, |s| s.string = Some(Held::new(new)));
    new
}
extern "C-unwind" fn as_length(this: Id, _: Sel) -> usize {
    let sel = intern_sel("string");
    let own = class_getMethodImplementation(object_getClass(this), sel) as usize == as_string as *const () as usize;
    if own { state(this, |s| s.text.len()) } else { send(send(this, "string", &[]), "length", &[]) as usize }
}
extern "C-unwind" fn as_at(this: Id, _: Sel, i: usize, range: *mut NSRange) -> Id {
    let found = state(this, |s| s.run(i).map(|(n, start)| (s.runs[n].1.get(), NSRange { location: start, length: s.runs[n].0 - start })));
    let Some((a, r)) = found else {
        raise("NSRangeException", &format!("-[{} attributesAtIndex:effectiveRange:]: Out of bounds", crate::payload::class_name_of(this)));
        return NIL;
    };
    if !range.is_null() {
        unsafe { *range = r };
    }
    a
}
/// Goes on in both directions while `same` says the attributes do.
fn longest(this: Id, i: usize, within: NSRange, same: impl Fn(Id) -> bool) -> NSRange {
    let (_, r) = at(this, i);
    let (mut from, mut to) = (r.location.max(within.location), r.end().min(within.end()));
    while from > within.location {
        let (a, r) = at(this, from - 1);
        if !same(a) {
            break;
        }
        from = r.location.max(within.location);
    }
    while to < within.end() {
        let (a, r) = at(this, to);
        if !same(a) {
            break;
        }
        to = r.end().min(within.end());
    }
    NSRange { location: from, length: to - from }
}
extern "C-unwind" fn as_at_longest(this: Id, _: Sel, i: usize, range: *mut NSRange, within: NSRange) -> Id {
    let (a, _) = at(this, i);
    if !range.is_null() {
        unsafe { *range = longest(this, i, within, |b| same_attributes(a, b)) };
    }
    a
}
fn value(attributes: Id, name: Id) -> Id {
    if attributes.is_null() { NIL } else { send(attributes, "objectForKey:", &[name as usize]) }
}
extern "C-unwind" fn as_one(this: Id, _: Sel, name: Id, i: usize, range: *mut NSRange) -> Id {
    let (a, r) = at(this, i);
    if !range.is_null() {
        unsafe { *range = r };
    }
    value(a, name)
}
fn same_value(a: Id, b: Id) -> bool {
    a == b || !a.is_null() && !b.is_null() && asks(a, "isEqual:", &[b as usize])
}
extern "C-unwind" fn as_one_longest(this: Id, _: Sel, name: Id, i: usize, range: *mut NSRange, within: NSRange) -> Id {
    let v = value(at(this, i).0, name);
    if !range.is_null() {
        unsafe { *range = longest(this, i, within, |b| same_value(v, value(b, name))) };
    }
    v
}
extern "C-unwind" fn as_part(this: Id, _: Sel, r: NSRange) -> Id {
    check(this, r, "attributedSubstringFromRange:");
    let text = utf16(send(this, "string", &[]))[r.location..r.end()].to_vec();
    let runs = runs(this, r).into_iter().map(|(x, a)| (x.end() - r.location, frozen(a))).collect();
    make(class("NSAttributedString"), Attributed { text, runs, string: None })
}
const BACKWARDS: usize = 1 << 1;
/// Each run, or each stretch with the same value of one attribute, until the block says stop.
fn each(this: Id, r: NSRange, options: usize, block: Id, name: Id) {
    const NOT_LONGEST: usize = 1 << 20;
    let mut all: Vec<(NSRange, Held)> = Vec::new();
    for (r, a) in runs(this, r) {
        let v = if name.is_null() { a } else { value(a, name) };
        match all.last_mut() {
            Some((l, w)) if !name.is_null() && options & NOT_LONGEST == 0 && same_value(w.get(), v) => l.length += r.length,
            _ => all.push((r, Held::new(v))),
        }
    }
    if options & BACKWARDS != 0 {
        all.reverse();
    }
    let mut stop = 0u8;
    for (r, v) in all {
        // The block may have made the string shorter.
        if r.end() > length(this) {
            break;
        }
        call(block, &[v.get() as u64, r.location as u64, r.length as u64, &mut stop as *mut u8 as u64]);
        if stop != 0 {
            break;
        }
    }
}
extern "C-unwind" fn as_each(this: Id, _: Sel, r: NSRange, options: usize, block: Id) {
    check(this, r, "enumerateAttributesInRange:options:usingBlock:");
    each(this, r, options, block, NIL);
}
extern "C-unwind" fn as_each_one(this: Id, _: Sel, name: Id, r: NSRange, options: usize, block: Id) {
    check(this, r, "enumerateAttribute:inRange:options:usingBlock:");
    each(this, r, options, block, name);
}
extern "C-unwind" fn as_equal(this: Id, _: Sel, other: Id) -> bool {
    if this == other {
        return true;
    }
    if !is_a(other, "NSAttributedString") {
        return false;
    }
    let (a, b) = (copied(this), copied(other));
    a.text == b.text && a.runs.len() == b.runs.len() && a.runs.iter().zip(&b.runs).all(|(x, y)| x.0 == y.0 && same_attributes(x.1.get(), y.1.get()))
}
extern "C-unwind" fn as_hash(this: Id, _: Sel) -> usize {
    send(send(this, "string", &[]), "hash", &[]) as usize
}
extern "C-unwind" fn as_copy(this: Id, _: Sel, _: Id) -> Id {
    if object_getClass(this) as Id == class("NSAttributedString") {
        return objc_retain(this);
    }
    objc_retain(make(class("NSAttributedString"), copied(this)))
}
extern "C-unwind" fn as_mutable_copy(this: Id, _: Sel, _: Id) -> Id {
    objc_retain(make(class("NSMutableAttributedString"), copied(this)))
}
extern "C-unwind" fn as_description(this: Id, _: Sel) -> Id {
    let c = copied(this);
    let (mut out, mut from) = (String::new(), 0);
    for (end, a) in &c.runs {
        out += &format!("{}{}", String::from_utf16_lossy(&c.text[from..*end]), string(send(a.get(), "description", &[])).unwrap_or_default());
        from = *end;
    }
    text(&out)
}

// ---------------------------------------------------------------- NSMutableAttributedString

extern "C-unwind" fn ms_replace(this: Id, _: Sel, r: NSRange, new: Id) {
    let n = state(this, |s| s.text.len());
    if r.end() > n {
        raise("NSRangeException", "NSMutableAttributedString replaceCharactersInRange:withString:: Out of bounds");
    }
    let new = utf16(new);
    state(this, |s| s.replace(r, &new));
}
extern "C-unwind" fn ms_set(this: Id, _: Sel, attributes: Id, r: NSRange) {
    let n = state(this, |s| s.text.len());
    if r.end() > n {
        raise("NSRangeException", "NSMutableAttributedString setAttributes:range:: Out of bounds");
    }
    state(this, |s| s.set(r, attributes));
}
fn replace_text(this: Id, r: NSRange, new: Id) {
    send(this, "replaceCharactersInRange:withString:", &[r.location, r.length, new as usize]);
}
fn set_attributes(this: Id, a: Id, r: NSRange) {
    send(this, "setAttributes:range:", &[a as usize, r.location, r.length]);
}
/// Changes the attributes of a range, run by run.
fn alter(this: Id, r: NSRange, f: impl Fn(Id)) {
    send(this, "beginEditing", &[]);
    for (r, a) in runs(this, r) {
        let new = objc_autorelease(send(if a.is_null() { empty() } else { a }, "mutableCopy", &[]));
        f(new);
        set_attributes(this, new, r);
    }
    send(this, "endEditing", &[]);
}
extern "C-unwind" fn ms_add(this: Id, _: Sel, name: Id, value: Id, r: NSRange) {
    check(this, r, "addAttribute:value:range:");
    if value.is_null() {
        raise("NSInvalidArgumentException", "NSMutableAttributedString addAttribute:value:range:: nil value");
    }
    alter(this, r, |a| {
        send(a, "setObject:forKey:", &[value as usize, name as usize]);
    });
}
extern "C-unwind" fn ms_add_all(this: Id, _: Sel, more: Id, r: NSRange) {
    check(this, r, "addAttributes:range:");
    if !more.is_null() {
        alter(this, r, |a| {
            send(a, "addEntriesFromDictionary:", &[more as usize]);
        });
    }
}
extern "C-unwind" fn ms_remove(this: Id, _: Sel, name: Id, r: NSRange) {
    check(this, r, "removeAttribute:range:");
    alter(this, r, |a| {
        send(a, "removeObjectForKey:", &[name as usize]);
    });
}
fn put(this: Id, r: NSRange, other: Id) {
    let new = copied(other);
    send(this, "beginEditing", &[]);
    replace_text(this, r, text(&String::from_utf16_lossy(&new.text)));
    let mut from = 0;
    for (end, a) in &new.runs {
        set_attributes(this, a.get(), NSRange { location: r.location + from, length: end - from });
        from = *end;
    }
    send(this, "endEditing", &[]);
}
extern "C-unwind" fn ms_put(this: Id, _: Sel, r: NSRange, other: Id) {
    check(this, r, "replaceCharactersInRange:withAttributedString:");
    put(this, r, other);
}
extern "C-unwind" fn ms_insert(this: Id, _: Sel, other: Id, i: usize) {
    let r = NSRange { location: i, length: 0 };
    check(this, r, "insertAttributedString:atIndex:");
    put(this, r, other);
}
extern "C-unwind" fn ms_append(this: Id, _: Sel, other: Id) {
    put(this, NSRange { location: length(this), length: 0 }, other);
}
extern "C-unwind" fn ms_delete(this: Id, _: Sel, r: NSRange) {
    check(this, r, "deleteCharactersInRange:");
    replace_text(this, r, text(""));
}
extern "C-unwind" fn ms_become(this: Id, _: Sel, other: Id) {
    put(this, NSRange { location: 0, length: length(this) }, other);
}
extern "C-unwind" fn ms_editing(_: Id, _: Sel) {
    // Changes are taken at once here; text storage has its own.
}

// ---------------------------------------------------------------- The string of one

/// `mutableString`: changes to it are changes to the attributed string.
#[derive(Default)]
struct Window(Held);
fn whole(this: Id) -> Id {
    with::<Window, _>(this, |w| w.0.get())
}
extern "C-unwind" fn ms_mutable_string(this: Id, _: Sel) -> Id {
    make(class("_ObuntuAttributedText"), Window(Held::new(this)))
}
extern "C-unwind" fn wi_length(this: Id, _: Sel) -> usize {
    length(whole(this))
}
extern "C-unwind" fn wi_character(this: Id, _: Sel, i: usize) -> u16 {
    send(send(whole(this), "string", &[]), "characterAtIndex:", &[i]) as usize as u16
}
extern "C-unwind" fn wi_utf8(this: Id, _: Sel) -> Id {
    send(send(whole(this), "string", &[]), "UTF8String", &[])
}
extern "C-unwind" fn wi_replace(this: Id, _: Sel, r: NSRange, new: Id) {
    replace_text(whole(this), r, new);
}
extern "C-unwind" fn wi_append(this: Id, _: Sel, new: Id) {
    let w = whole(this);
    replace_text(w, NSRange { location: length(w), length: 0 }, new);
}
extern "C-unwind" fn wi_insert(this: Id, _: Sel, new: Id, i: usize) {
    replace_text(whole(this), NSRange { location: i, length: 0 }, new);
}
extern "C-unwind" fn wi_delete(this: Id, _: Sel, r: NSRange) {
    replace_text(whole(this), r, text(""));
}
extern "C-unwind" fn wi_set(this: Id, _: Sel, new: Id) {
    let w = whole(this);
    replace_text(w, NSRange { location: 0, length: length(w) }, new);
}
/// Each found is replaced by itself, so that what is around it keeps its attributes.
extern "C-unwind" fn wi_replace_all(this: Id, _: Sel, old: Id, new: Id, options: usize, r: NSRange) -> usize {
    let w = whole(this);
    let part = send(send(w, "string", &[]), "substringWithRange:", &[r.location, r.length]);
    let (part, wanted) = (utf16(part), utf16(old));
    if wanted.is_empty() {
        return 0;
    }
    const ANY_CASE: usize = 1;
    let plain = |v: &[u16]| if options & ANY_CASE != 0 { String::from_utf16_lossy(v).to_lowercase() } else { String::from_utf16_lossy(v) };
    let (mut found, mut i, key) = (Vec::new(), 0, plain(&wanted));
    while i + wanted.len() <= part.len() {
        if plain(&part[i..i + wanted.len()]) == key {
            found.push(i);
            i += wanted.len();
        } else {
            i += 1;
        }
    }
    found.iter().rev().for_each(|i| replace_text(w, NSRange { location: r.location + i, length: wanted.len() }, new));
    found.len()
}
extern "C-unwind" fn wi_copy(this: Id, _: Sel, zone: Id) -> Id {
    send(send(whole(this), "string", &[]), "copyWithZone:", &[zone as usize])
}

pub(crate) fn register() {
    let a = define::<Attributed>("NSAttributedString", "NSObject");
    methods(a, &[
        ("init", init::<Attributed> as P),
        ("initWithString:", as_init_string as P),
        ("initWithString:attributes:", as_init as P),
        ("initWithAttributedString:", as_init_from as P),
        ("string", as_string as P),
        ("length", as_length as P),
        ("attributesAtIndex:effectiveRange:", as_at as P),
        ("attributesAtIndex:longestEffectiveRange:inRange:", as_at_longest as P),
        ("attribute:atIndex:effectiveRange:", as_one as P),
        ("attribute:atIndex:longestEffectiveRange:inRange:", as_one_longest as P),
        ("attributedSubstringFromRange:", as_part as P),
        ("enumerateAttributesInRange:options:usingBlock:", as_each as P),
        ("enumerateAttribute:inRange:options:usingBlock:", as_each_one as P),
        ("isEqualToAttributedString:", as_equal as P),
        ("isEqual:", as_equal as P),
        ("hash", as_hash as P),
        ("copyWithZone:", as_copy as P),
        ("mutableCopyWithZone:", as_mutable_copy as P),
        ("description", as_description as P),
    ]);
    let m = define::<Attributed>("NSMutableAttributedString", "NSAttributedString");
    methods(m, &[
        ("replaceCharactersInRange:withString:", ms_replace as P),
        ("setAttributes:range:", ms_set as P),
        ("addAttribute:value:range:", ms_add as P),
        ("addAttributes:range:", ms_add_all as P),
        ("removeAttribute:range:", ms_remove as P),
        ("replaceCharactersInRange:withAttributedString:", ms_put as P),
        ("insertAttributedString:atIndex:", ms_insert as P),
        ("appendAttributedString:", ms_append as P),
        ("deleteCharactersInRange:", ms_delete as P),
        ("setAttributedString:", ms_become as P),
        ("beginEditing", ms_editing as P),
        ("endEditing", ms_editing as P),
        ("mutableString", ms_mutable_string as P),
    ]);
    let w = define::<Window>("_ObuntuAttributedText", "NSMutableString");
    methods(w, &[
        ("length", wi_length as P),
        ("characterAtIndex:", wi_character as P),
        ("UTF8String", wi_utf8 as P),
        ("replaceCharactersInRange:withString:", wi_replace as P),
        ("appendString:", wi_append as P),
        ("insertString:atIndex:", wi_insert as P),
        ("deleteCharactersInRange:", wi_delete as P),
        ("setString:", wi_set as P),
        ("replaceOccurrencesOfString:withString:options:range:", wi_replace_all as P),
        ("copyWithZone:", wi_copy as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(s: &str) -> Id {
        crate::init_foundation_classes();
        send(send(class("NSMutableAttributedString"), "alloc", &[]), "initWithString:", &[text(s) as usize])
    }
    fn key(k: &str) -> usize {
        text(k) as usize
    }
    fn shape(s: Id) -> Vec<(String, usize)> {
        let t = string(send(s, "string", &[])).unwrap();
        let t: Vec<u16> = t.encode_utf16().collect();
        runs(s, NSRange { location: 0, length: t.len() }).into_iter().map(|(r, a)| (String::from_utf16_lossy(&t[r.location..r.end()]), send(a, "count", &[]) as usize)).collect()
    }
    fn is(got: &[(String, usize)], want: &[(&str, usize)]) {
        assert_eq!(got.iter().map(|(a, b)| (a.as_str(), *b)).collect::<Vec<_>>(), want);
    }

    #[test]
    fn attributes_cover_ranges_and_move_with_the_text() {
        let s = new("one two three");
        // A range takes two words, more than `send` has room for with three others.
        let add = |k: &str, l: usize, n: usize| {
            let d = send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[key("yes"), key(k)]);
            send(s, "addAttributes:range:", &[d as usize, l, n]);
        };
        add("bold", 4, 3);
        is(&shape(s), &[("one ", 0), ("two", 1), (" three", 0)]);
        add("red", 0, 5);
        is(&shape(s), &[("one ", 1), ("t", 2), ("wo", 1), (" three", 0)]);
        send(s, "replaceCharactersInRange:withString:", &[5, 1, key("WWW")]);
        is(&shape(s), &[("one ", 1), ("t", 2), ("WWWo", 1), (" three", 0)]);
        send(s, "deleteCharactersInRange:", &[0, 5]);
        is(&shape(s), &[("WWWo", 1), (" three", 0)]);
        send(s, "removeAttribute:range:", &[key("bold"), 0, 10]);
        is(&shape(s), &[("WWWo three", 0)]);
    }

    #[test]
    fn pieces_and_copies_keep_their_attributes() {
        let s = new("ab");
        let d = send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[key("yes"), key("k")]);
        let t = send(send(class("NSAttributedString"), "alloc", &[]), "initWithString:attributes:", &[key("XY"), d as usize]);
        send(s, "insertAttributedString:atIndex:", &[t as usize, 1]);
        is(&shape(s), &[("a", 0), ("XY", 1), ("b", 0)]);
        let part = send(s, "attributedSubstringFromRange:", &[2, 2]);
        is(&shape(part), &[("Y", 1), ("b", 0)]);
        let copy = send(s, "copy", &[]);
        assert!(asks(copy, "isEqualToAttributedString:", &[s as usize]));
        send(send(s, "mutableString", &[]), "appendString:", &[key("!")]);
        assert_eq!(string(send(s, "string", &[])).as_deref(), Some("aXYb!"));
        assert!(!asks(copy, "isEqual:", &[s as usize]), "a copy stays as it was");
        assert_eq!(string(send(copy, "string", &[])).as_deref(), Some("aXYb"));
    }
}
