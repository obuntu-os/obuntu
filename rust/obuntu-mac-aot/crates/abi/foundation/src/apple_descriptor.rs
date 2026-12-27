//! `NSAppleEventDescriptor`: what an Apple event is made of. Apps are told of a link to open with one.

use crate::support::*;

const fn code(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}
const TEXT: u32 = code(b"utf8");
const WHOLE: u32 = code(b"long");
const REAL: u32 = code(b"doub");
const TRUTH: u32 = code(b"bool");
const YES: u32 = code(b"true");
const NO: u32 = code(b"fals");
const TYPE: u32 = code(b"type");
const ENUM: u32 = code(b"enum");
const FILE: u32 = code(b"furl");
const LIST: u32 = code(b"list");
const RECORD: u32 = code(b"reco");
const EVENT: u32 = code(b"aevt");
const NOTHING: u32 = code(b"null");
/// What an event is mostly about: `keyDirectObject`.
pub const DIRECT: u32 = code(b"----");

#[derive(Default)]
struct Descriptor {
    kind: u32,
    bytes: Vec<u8>,
    /// The parts of a list, or with their names those of a record or an event.
    parts: Vec<(u32, Held)>,
    attributes: Vec<(u32, Held)>,
    event: (u32, u32),
}
fn state<R>(o: Id, f: impl FnOnce(&mut Descriptor) -> R) -> R {
    with::<Descriptor, _>(o, f)
}
fn new(kind: u32, bytes: Vec<u8>) -> Id {
    make(class("NSAppleEventDescriptor"), Descriptor { kind, bytes, ..Descriptor::default() })
}
fn value(o: Id) -> (u32, Vec<u8>) {
    state(o, |d| (d.kind, d.bytes.clone()))
}
fn number_of(o: Id) -> Option<f64> {
    let (kind, b) = value(o);
    match kind {
        WHOLE | TYPE | ENUM => b.try_into().ok().map(|b| i32::from_ne_bytes(b) as f64),
        REAL => b.try_into().ok().map(f64::from_ne_bytes),
        YES => Some(1.0),
        NO => Some(0.0),
        TRUTH => b.first().map(|&b| (b != 0) as u8 as f64),
        TEXT | FILE => String::from_utf8(b).ok()?.trim().parse().ok(),
        _ => None,
    }
}
fn words(o: Id) -> Option<String> {
    let (kind, b) = value(o);
    match kind {
        TEXT | FILE => String::from_utf8(b).ok(),
        TYPE | ENUM => b.try_into().ok().map(|b| String::from_utf8_lossy(&u32::from_ne_bytes(b).to_be_bytes()).into_owned()),
        YES | NO | TRUTH => number_of(o).map(|n| if n != 0.0 { "true" } else { "false" }.into()),
        _ => number_of(o).map(|n| n.to_string()),
    }
}

extern "C-unwind" fn of_text(_: Id, _: Sel, s: Id) -> Id {
    string(s).map_or(NIL, |s| new(TEXT, s.into_bytes()))
}
extern "C-unwind" fn of_whole(_: Id, _: Sel, n: i32) -> Id {
    new(WHOLE, n.to_ne_bytes().into())
}
extern "C-unwind" fn of_real(_: Id, _: Sel, n: f64) -> Id {
    new(REAL, n.to_ne_bytes().into())
}
extern "C-unwind" fn of_truth(_: Id, _: Sel, yes: bool) -> Id {
    new(if yes { YES } else { NO }, Vec::new())
}
extern "C-unwind" fn of_type(_: Id, _: Sel, t: u32) -> Id {
    new(TYPE, t.to_ne_bytes().into())
}
extern "C-unwind" fn of_enum(_: Id, _: Sel, t: u32) -> Id {
    new(ENUM, t.to_ne_bytes().into())
}
extern "C-unwind" fn of_url(_: Id, _: Sel, url: Id) -> Id {
    string(send(url, "absoluteString", &[])).map_or(NIL, |s| new(FILE, s.into_bytes()))
}
extern "C-unwind" fn of_bytes(_: Id, _: Sel, kind: u32, data: Id) -> Id {
    new(kind, crate::values::nsdata_to_vec(data).unwrap_or_default())
}
extern "C-unwind" fn of_pointer(_: Id, _: Sel, kind: u32, bytes: *const u8, length: usize) -> Id {
    // SAFETY: the caller's bytes.
    new(kind, if bytes.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(bytes, length) }.to_vec() })
}
extern "C-unwind" fn nothing(_: Id, _: Sel) -> Id {
    new(NOTHING, Vec::new())
}
extern "C-unwind" fn list_new(_: Id, _: Sel) -> Id {
    new(LIST, Vec::new())
}
extern "C-unwind" fn record_new(_: Id, _: Sel) -> Id {
    new(RECORD, Vec::new())
}
extern "C-unwind" fn event_new(_: Id, _: Sel, class: u32, id: u32, _to: Id, _answer: i16, _transaction: i32) -> Id {
    event(class, id)
}
/// A new event with nothing in it.
pub fn event(class: u32, id: u32) -> Id {
    let e = new(EVENT, Vec::new());
    state(e, |d| d.event = (class, id));
    e
}
/// A new event about a link or a text.
pub fn event_about(class: u32, id: u32, what: &str) -> Id {
    let e = event(class, id);
    let part = Held::new(new(TEXT, what.as_bytes().to_vec()));
    state(e, |d| d.parts.push((DIRECT, part)));
    e
}

extern "C-unwind" fn kind(this: Id, _: Sel) -> u32 {
    state(this, |d| d.kind)
}
extern "C-unwind" fn data(this: Id, _: Sel) -> Id {
    objc_autorelease(crate::values::nsdata_from_bytes(&value(this).1))
}
extern "C-unwind" fn text_of(this: Id, _: Sel) -> Id {
    words(this).map_or(NIL, |s| text(&s))
}
extern "C-unwind" fn whole_of(this: Id, _: Sel) -> i32 {
    number_of(this).unwrap_or(0.0) as i32
}
extern "C-unwind" fn real_of(this: Id, _: Sel) -> f64 {
    number_of(this).unwrap_or(0.0)
}
extern "C-unwind" fn truth_of(this: Id, _: Sel) -> bool {
    match value(this) {
        (TEXT, b) => b.eq_ignore_ascii_case(b"true") || b.eq_ignore_ascii_case(b"yes"),
        _ => number_of(this).unwrap_or(0.0) != 0.0,
    }
}
extern "C-unwind" fn code_of(this: Id, _: Sel) -> u32 {
    match value(this) {
        (TYPE | ENUM, b) => b.try_into().map_or(0, u32::from_ne_bytes),
        _ => 0,
    }
}
extern "C-unwind" fn url_of(this: Id, _: Sel) -> Id {
    match value(this) {
        (FILE, b) => send(class("NSURL"), "URLWithString:", &[text(&String::from_utf8_lossy(&b)) as usize]),
        _ => NIL,
    }
}
extern "C-unwind" fn event_class(this: Id, _: Sel) -> u32 {
    state(this, |d| d.event.0)
}
extern "C-unwind" fn event_id(this: Id, _: Sel) -> u32 {
    state(this, |d| d.event.1)
}
fn find(all: &[(u32, Held)], key: u32) -> Id {
    all.iter().find(|p| p.0 == key).map_or(NIL, |p| p.1.get())
}
fn put(all: &mut Vec<(u32, Held)>, key: u32, v: Held) -> Option<Held> {
    if let Some(p) = all.iter_mut().find(|p| p.0 == key) {
        return Some(std::mem::replace(&mut p.1, v));
    }
    all.push((key, v));
    None
}
extern "C-unwind" fn part(this: Id, _: Sel, key: u32) -> Id {
    state(this, |d| find(&d.parts, key))
}
extern "C-unwind" fn set_part(this: Id, _: Sel, v: Id, key: u32) {
    let v = Held::new(v);
    let _old = state(this, |d| put(&mut d.parts, key, v));
}
extern "C-unwind" fn remove_part(this: Id, _: Sel, key: u32) {
    let _old = state(this, |d| d.parts.iter().position(|p| p.0 == key).map(|i| d.parts.remove(i)));
}
extern "C-unwind" fn attribute(this: Id, _: Sel, key: u32) -> Id {
    state(this, |d| find(&d.attributes, key))
}
extern "C-unwind" fn set_attribute(this: Id, _: Sel, v: Id, key: u32) {
    let v = Held::new(v);
    let _old = state(this, |d| put(&mut d.attributes, key, v));
}
extern "C-unwind" fn count(this: Id, _: Sel) -> isize {
    state(this, |d| d.parts.len() as isize)
}
/// The parts of a list are counted from one.
extern "C-unwind" fn at(this: Id, _: Sel, i: isize) -> Id {
    state(this, |d| d.parts.get((i - 1) as usize).map_or(NIL, |p| p.1.get()))
}
extern "C-unwind" fn key_at(this: Id, _: Sel, i: isize) -> u32 {
    state(this, |d| d.parts.get((i - 1) as usize).map_or(0, |p| p.0))
}
/// Takes the place of the one there; nought and those past the end come last.
extern "C-unwind" fn put_at(this: Id, _: Sel, v: Id, i: isize) {
    let v = Held::new(v);
    let _old = state(this, |d| match d.parts.get_mut((i - 1) as usize) {
        Some(p) => Some(std::mem::replace(&mut p.1, v)),
        None => {
            d.parts.push((0, v));
            None
        }
    });
}
extern "C-unwind" fn remove_at(this: Id, _: Sel, i: isize) {
    let _old = state(this, |d| (i >= 1 && i as usize <= d.parts.len()).then(|| d.parts.remove(i as usize - 1)));
}
extern "C-unwind" fn as_kind(this: Id, _: Sel, to: u32) -> Id {
    if state(this, |d| d.kind) == to {
        return this;
    }
    let number = number_of(this);
    match to {
        TEXT => words(this).map_or(NIL, |w| new(TEXT, w.into_bytes())),
        WHOLE => number.map_or(NIL, |n| new(WHOLE, (n as i32).to_ne_bytes().into())),
        REAL => number.map_or(NIL, |n| new(REAL, n.to_ne_bytes().into())),
        LIST => {
            let (l, one) = (new(LIST, Vec::new()), Held::new(this));
            state(l, |d| d.parts.push((0, one)));
            l
        }
        _ => NIL,
    }
}

pub fn register() {
    let c = define::<Descriptor>("NSAppleEventDescriptor", "NSObject");
    class_methods(c, &[
        ("descriptorWithString:", of_text as P), ("descriptorWithInt32:", of_whole as P), ("descriptorWithDouble:", of_real as P), ("descriptorWithBoolean:", of_truth as P), ("descriptorWithTypeCode:", of_type as P),
        ("descriptorWithEnumCode:", of_enum as P), ("descriptorWithFileURL:", of_url as P), ("descriptorWithDescriptorType:data:", of_bytes as P), ("descriptorWithDescriptorType:bytes:length:", of_pointer as P),
        ("nullDescriptor", nothing as P), ("listDescriptor", list_new as P), ("recordDescriptor", record_new as P), ("appleEventWithEventClass:eventID:targetDescriptor:returnID:transactionID:", event_new as P),
    ]);
    methods(c, &[
        ("descriptorType", kind as P), ("data", data as P), ("stringValue", text_of as P), ("int32Value", whole_of as P), ("doubleValue", real_of as P), ("booleanValue", truth_of as P), ("typeCodeValue", code_of as P), ("enumCodeValue", code_of as P),
        ("fileURLValue", url_of as P), ("eventClass", event_class as P), ("eventID", event_id as P), ("paramDescriptorForKeyword:", part as P), ("setParamDescriptor:forKeyword:", set_part as P), ("removeParamDescriptorWithKeyword:", remove_part as P),
        ("descriptorForKeyword:", part as P), ("setDescriptor:forKeyword:", set_part as P), ("removeDescriptorWithKeyword:", remove_part as P), ("attributeDescriptorForKeyword:", attribute as P), ("setAttributeDescriptor:forKeyword:", set_attribute as P),
        ("numberOfItems", count as P), ("descriptorAtIndex:", at as P), ("keywordForDescriptorAtIndex:", key_at as P), ("insertDescriptor:atIndex:", put_at as P), ("removeDescriptorAtIndex:", remove_at as P), ("coerceToDescriptorType:", as_kind as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_carries_what_it_is_about() {
        crate::init_foundation_classes();
        let e = event_about(code(b"GURL"), code(b"GURL"), "x-app://one");
        let about = send(e, "paramDescriptorForKeyword:", &[DIRECT as usize]);
        assert_eq!(string(send(about, "stringValue", &[])).as_deref(), Some("x-app://one"));
        assert_eq!(send(e, "eventClass", &[]) as u32, code(b"GURL"));
        let l = send(class("NSAppleEventDescriptor"), "listDescriptor", &[]);
        for n in [7usize, 8] {
            let d = send(class("NSAppleEventDescriptor"), "descriptorWithInt32:", &[n]);
            send(l, "insertDescriptor:atIndex:", &[d as usize, 0]);
        }
        let second = send(l, "descriptorAtIndex:", &[2]);
        assert_eq!((send(l, "numberOfItems", &[]) as usize, send(second, "int32Value", &[]) as i32), (2, 8));
        let words = send(second, "coerceToDescriptorType:", &[TEXT as usize]);
        assert_eq!(string(send(words, "stringValue", &[])).as_deref(), Some("8"));
    }
}
