//! Looks a layout manager lays over its text without changing the text: how editors colour code.

use crate::drawing::colour;
use crate::text_system::{range, Shown};
use obuntu_abi_foundation::attributed::NSRange;
use obuntu_abi_foundation::support::*;
use obuntu_bridge_cg::typeset::{Rich, Style};
use std::ops::Range;

/// Each look with the units it is on. No two of the same name are on the same unit.
#[derive(Default)]
pub(crate) struct Looks(Vec<(Range<usize>, String, Held)>);
impl Looks {
    /// Takes looks off a range: those with a name, or all.
    fn clear(&mut self, r: &Range<usize>, name: Option<&str>) -> Vec<Held> {
        let (mut kept, mut gone) = (Vec::with_capacity(self.0.len()), Vec::new());
        for (at, n, v) in std::mem::take(&mut self.0) {
            if at.end <= r.start || at.start >= r.end || name.is_some_and(|x| x != n) {
                kept.push((at, n, v));
                continue;
            }
            for part in [at.start..r.start.min(at.end), r.end.max(at.start)..at.end] {
                if part.start < part.end {
                    kept.push((part, n.clone(), v.clone()));
                }
            }
            gone.push(v);
        }
        self.0 = kept;
        gone
    }
    /// The text changed: `new` is what is there now, `delta` how much longer it is.
    pub(crate) fn moved(&mut self, new: Range<usize>, delta: isize) {
        let old_end = (new.end as isize - delta).max(new.start as isize) as usize;
        let to = |i: usize| if i <= new.start { i } else if i >= old_end { (i as isize + delta).max(0) as usize } else { new.start };
        for l in &mut self.0 {
            l.0 = to(l.0.start)..to(l.0.end);
        }
        self.0.retain(|l| l.0.start < l.0.end);
    }
    /// Lays the looks over text that is about to be laid out.
    pub(crate) fn paint(&self, r: &mut Rich) {
        if self.0.is_empty() {
            return;
        }
        // Where the text has to be cut, and the byte each such unit is at.
        let mut cuts: Vec<usize> = self.0.iter().flat_map(|l| [l.0.start, l.0.end]).collect();
        cuts.sort_unstable();
        cuts.dedup();
        let (mut bytes, mut units, mut next) = (Vec::with_capacity(cuts.len()), 0, 0);
        for (byte, c) in r.text.char_indices() {
            while next < cuts.len() && cuts[next] <= units {
                bytes.push(byte);
                next += 1;
            }
            units += c.len_utf16();
        }
        bytes.resize(cuts.len(), r.text.len());
        let byte = |unit: usize| bytes[cuts.binary_search(&unit).unwrap_or(0)];
        let mut runs: Vec<(usize, Style)> = Vec::with_capacity(r.runs.len() + bytes.len());
        let (mut from, mut cut) = (0, 0);
        for (end, style) in r.runs.drain(..) {
            while cut < bytes.len() && bytes[cut] < end {
                if bytes[cut] > from {
                    from = bytes[cut];
                    runs.push((from, style.clone()));
                }
                cut += 1;
            }
            from = end;
            runs.push((end, style));
        }
        for (at, name, v) in &self.0 {
            let (a, b) = (byte(at.start), byte(at.end));
            let first = runs.partition_point(|x| x.0 <= a);
            for (_, s) in runs[first..].iter_mut().take_while(|x| x.0 <= b) {
                let number = || asks_real(v.get(), "doubleValue") as u32;
                match name.as_str() {
                    "NSColor" => s.color = Some(colour(v.get())),
                    "NSBackgroundColor" => s.background = Some(colour(v.get())),
                    "NSUnderline" => s.underline = (number() & 0xff).min(1),
                    "NSStrikethrough" => s.strike = (number() & 0xff).min(1),
                    "NSUnderlineColor" => s.line_color = Some(colour(v.get())),
                    _ => (),
                }
            }
        }
        r.runs = runs;
    }
}
fn span(r: NSRange) -> Range<usize> {
    r.location..r.location + r.length
}
extern "C-unwind" fn add_one(this: Id, _: Sel, name: Id, v: Id, r: NSRange) {
    let (name, v, r) = (string(name).unwrap_or_default(), Held::new(v), span(r));
    let _old = Shown::change(this, |l| {
        let old = l.clear(&r, Some(&name));
        if r.start < r.end {
            l.0.push((r, name, v));
        }
        old
    });
}
extern "C-unwind" fn add_many(this: Id, s: Sel, all: Id, r: NSRange) {
    for k in list(send(all, "allKeys", &[])) {
        add_one(this, s, k, send(all, "objectForKey:", &[k as usize]), r);
    }
}
extern "C-unwind" fn set_many(this: Id, s: Sel, all: Id, r: NSRange) {
    let _old = Shown::change(this, |l| l.clear(&span(r), None));
    if !all.is_null() {
        add_many(this, s, all, r);
    }
}
extern "C-unwind" fn remove(this: Id, _: Sel, name: Id, r: NSRange) {
    let name = string(name).unwrap_or_default();
    let _old = Shown::change(this, |l| l.clear(&span(r), Some(&name)));
}
/// What is on a unit, and the range around it that is the same.
fn there(this: Id, i: usize, name: Option<&str>) -> (Vec<(String, Held)>, Range<usize>) {
    Shown::read(this, |l| {
        let (mut on, mut around) = (Vec::new(), 0..usize::MAX);
        for (at, n, v) in l.0.iter().filter(|x| name.is_none_or(|w| w == x.1)) {
            if at.contains(&i) {
                on.push((n.clone(), v.clone()));
                around = around.start.max(at.start)..around.end.min(at.end);
            } else if at.end <= i {
                around.start = around.start.max(at.end);
            } else {
                around.end = around.end.min(at.start);
            }
        }
        (on, around)
    })
}
fn tell(this: Id, out: *mut NSRange, r: Range<usize>) {
    if !out.is_null() {
        let end = r.end.min(send(this, "numberOfGlyphs", &[]) as usize);
        // SAFETY: the caller's place for a range.
        unsafe { *out = range(r.start.min(end), end.saturating_sub(r.start)) };
    }
}
extern "C-unwind" fn all_at(this: Id, _: Sel, i: usize, out: *mut NSRange) -> Id {
    let (on, around) = there(this, i, None);
    tell(this, out, around);
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    for (n, v) in on {
        send(d, "setObject:forKey:", &[v.get() as usize, text(&n) as usize]);
    }
    d
}
extern "C-unwind" fn one_at(this: Id, _: Sel, name: Id, i: usize, out: *mut NSRange) -> Id {
    let (on, around) = there(this, i, Some(&string(name).unwrap_or_default()));
    tell(this, out, around);
    on.first().map_or(NIL, |o| o.1.get())
}
extern "C-unwind" fn one_at_within(this: Id, s: Sel, name: Id, i: usize, out: *mut NSRange, limit: NSRange) -> Id {
    let v = one_at(this, s, name, i, out);
    if !out.is_null() {
        // SAFETY: the caller's place for a range, just written.
        let r = span(unsafe { *out });
        let (a, b) = (r.start.max(limit.location), r.end.min(limit.location + limit.length));
        unsafe { *out = range(a, b.saturating_sub(a)) };
    }
    v
}

pub(crate) fn register() {
    methods(class("NSLayoutManager"), &[
        ("addTemporaryAttribute:value:forCharacterRange:", add_one as P),
        ("addTemporaryAttributes:forCharacterRange:", add_many as P),
        ("setTemporaryAttributes:forCharacterRange:", set_many as P),
        ("removeTemporaryAttribute:forCharacterRange:", remove as P),
        ("temporaryAttributesAtCharacterIndex:effectiveRange:", all_at as P),
        ("temporaryAttribute:atCharacterIndex:effectiveRange:", one_at as P),
        ("temporaryAttribute:atCharacterIndex:longestEffectiveRange:inRange:", one_at_within as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_are_laid_over_moved_and_taken_off() {
        crate::init_appkit_classes();
        let red = Held::new(send(class("NSColor"), "redColor", &[]));
        let mut l = Looks::default();
        // The é is two bytes and one unit.
        l.0.push((1..3, "NSColor".into(), red.clone()));
        let style = Style::new(obuntu_bridge_cg::CTFont::styled("", 12.0, false), None);
        let mut r = Rich::plain("é one", style, Default::default());
        l.paint(&mut r);
        assert_eq!(r.runs.iter().map(|x| (x.0, x.1.color.is_some())).collect::<Vec<_>>(), [(2, false), (4, true), (6, false)]);
        // Two units typed at the start.
        l.moved(0..2, 2);
        assert_eq!(l.0[0].0, 3..5);
        l.clear(&(4..9), Some("NSColor"));
        assert_eq!(l.0.iter().map(|x| x.0.clone()).collect::<Vec<_>>(), [3..4]);
    }
}
