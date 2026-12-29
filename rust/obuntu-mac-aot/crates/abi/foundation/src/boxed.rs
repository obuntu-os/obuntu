//! `NSValue`: any C value in an object, with its type.

use crate::attributed::NSRange;
use crate::payload::{add_class_method, add_method, define_class, get_class};
use crate::support::*;
use std::ffi::{c_char, CStr, CString};
use std::sync::Mutex;

#[derive(Clone, Default, PartialEq)]
struct Boxed {
    kind: CString,
    bytes: Vec<u8>,
}
const POINT: &CStr = c"{CGPoint=dd}";
const SIZE: &CStr = c"{CGSize=dd}";
const RECT: &CStr = c"{CGRect={CGPoint=dd}{CGSize=dd}}";
const EDGES: &CStr = c"{NSEdgeInsets=dddd}";
const RANGE: &CStr = c"{_NSRange=QQ}";
const POINTER: &CStr = c"^v";
const OBJECT: &CStr = c"@";

fn boxed(o: Id) -> Boxed {
    with::<Boxed, _>(o, |b| b.clone())
}
fn new(kind: &CStr, bytes: &[u8]) -> Id {
    make(class("NSValue"), Boxed { kind: kind.to_owned(), bytes: bytes.to_vec() })
}
fn words(kind: &CStr, w: &[u64]) -> Id {
    new(kind, &w.iter().flat_map(|w| w.to_ne_bytes()).collect::<Vec<u8>>())
}
/// The nth word of what is in it; nothing past its end.
fn word(o: Id, n: usize) -> u64 {
    with::<Boxed, _>(o, |b| b.bytes.get(n * 8..n * 8 + 8).map_or(0, |b| u64::from_ne_bytes(b.try_into().unwrap())))
}
fn real(o: Id, n: usize) -> f64 {
    f64::from_bits(word(o, n))
}
fn read(from: *const u8, kind: *const c_char) -> Boxed {
    if kind.is_null() {
        return Boxed::default();
    }
    let kind = unsafe { CStr::from_ptr(kind) }.to_owned();
    let n = crate::invocation::size_of_type(kind.as_bytes());
    let bytes = if from.is_null() { vec![0; n] } else { unsafe { std::slice::from_raw_parts(from, n) }.to_vec() };
    Boxed { kind, bytes }
}
extern "C-unwind" fn with_bytes(_: Id, _: Sel, from: *const u8, kind: *const c_char) -> Id {
    make(class("NSValue"), read(from, kind))
}
extern "C-unwind" fn init_bytes(o: Id, _: Sel, from: *const u8, kind: *const c_char) -> Id {
    with::<Boxed, _>(o, |b| *b = read(from, kind));
    o
}
extern "C-unwind" fn kind_of(o: Id, _: Sel) -> *const c_char {
    // It stays where it is as long as the object does.
    with::<Boxed, _>(o, |b| b.kind.as_ptr())
}
extern "C-unwind" fn get(o: Id, _: Sel, to: *mut u8) {
    let b = boxed(o);
    if !to.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(b.bytes.as_ptr(), to, b.bytes.len()) };
    }
}
extern "C-unwind" fn get_sized(o: Id, _: Sel, to: *mut u8, n: usize) {
    let b = boxed(o);
    if !to.is_null() {
        unsafe { std::ptr::copy_nonoverlapping(b.bytes.as_ptr(), to, b.bytes.len().min(n)) };
    }
}
extern "C-unwind" fn equal(o: Id, _: Sel, other: Id) -> bool {
    o == other || is_a(other, "NSValue") && !is_a(other, "NSNumber") && boxed(o) == boxed(other)
}
extern "C-unwind" fn hash(o: Id, _: Sel) -> usize {
    boxed(o).bytes.iter().fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(*b as usize))
}
extern "C-unwind" fn describe(o: Id, _: Sel) -> Id {
    let b = boxed(o);
    let r = |n: usize| real(o, n);
    let said = match b.kind.as_c_str() {
        k if k == POINT => format!("NSPoint: {{{}, {}}}", r(0), r(1)),
        k if k == SIZE => format!("NSSize: {{{}, {}}}", r(0), r(1)),
        k if k == RECT => format!("NSRect: {{{{{}, {}}}, {{{}, {}}}}}", r(0), r(1), r(2), r(3)),
        k if k == RANGE => format!("NSRange: {{{}, {}}}", word(o, 0), word(o, 1)),
        k if k == EDGES => format!("NSEdgeInsets: {{{}, {}, {}, {}}}", r(0), r(1), r(2), r(3)),
        _ => format!("{{length = {}, bytes = 0x{}}}", b.bytes.len(), b.bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()),
    };
    text(&said)
}
#[repr(C)]
#[derive(Clone, Copy)]
struct Two(f64, f64);
#[repr(C)]
#[derive(Clone, Copy)]
struct Four(f64, f64, f64, f64);
extern "C-unwind" fn with_two<const SIZES: bool>(_: Id, _: Sel, v: Two) -> Id {
    words(if SIZES { SIZE } else { POINT }, &[v.0.to_bits(), v.1.to_bits()])
}
extern "C-unwind" fn two(o: Id, _: Sel) -> Two {
    Two(real(o, 0), real(o, 1))
}
extern "C-unwind" fn with_four<const INSETS: bool>(_: Id, _: Sel, v: Four) -> Id {
    words(if INSETS { EDGES } else { RECT }, &[v.0, v.1, v.2, v.3].map(f64::to_bits))
}
extern "C-unwind" fn four(o: Id, _: Sel) -> Four {
    Four(real(o, 0), real(o, 1), real(o, 2), real(o, 3))
}
extern "C-unwind" fn with_range(_: Id, _: Sel, r: NSRange) -> Id {
    words(RANGE, &[r.location as u64, r.length as u64])
}
extern "C-unwind" fn range(o: Id, _: Sel) -> NSRange {
    NSRange { location: word(o, 0) as usize, length: word(o, 1) as usize }
}
extern "C-unwind" fn with_word<const IS_OBJECT: bool>(_: Id, _: Sel, p: u64) -> Id {
    words(if IS_OBJECT { OBJECT } else { POINTER }, &[p])
}
extern "C-unwind" fn pointer(o: Id, _: Sel) -> u64 {
    word(o, 0)
}

/// Before numbers, which are values too.
pub(crate) fn register() {
    let c = define_class::<Mutex<Boxed>>("NSValue", get_class("NSObject"));
    for (s, f) in [
        ("valueWithBytes:objCType:", with_bytes as P),
        ("value:withObjCType:", with_bytes as P),
        ("valueWithPoint:", with_two::<false> as P),
        ("valueWithSize:", with_two::<true> as P),
        ("valueWithRect:", with_four::<false> as P),
        ("valueWithEdgeInsets:", with_four::<true> as P),
        ("valueWithRange:", with_range as P),
        ("valueWithPointer:", with_word::<false> as P),
        ("valueWithNonretainedObject:", with_word::<true> as P),
    ] {
        add_class_method(c, s, f);
    }
    for (s, f) in [
        ("initWithBytes:objCType:", init_bytes as P),
        ("objCType", kind_of as P),
        ("getValue:", get as P),
        ("getValue:size:", get_sized as P),
        ("pointValue", two as P),
        ("sizeValue", two as P),
        ("rectValue", four as P),
        ("edgeInsetsValue", four as P),
        ("rangeValue", range as P),
        ("pointerValue", pointer as P),
        ("nonretainedObjectValue", pointer as P),
        ("isEqualToValue:", equal as P),
        ("isEqual:", equal as P),
        ("hash", hash as P),
        ("description", describe as P),
        ("copyWithZone:", same as P),
    ] {
        add_method(c, s, f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_keeps_its_bytes_and_its_type() {
        crate::init_foundation_classes();
        let r = [1.0f64, 2.0, 30.0, 40.0];
        let v = with_bytes(NIL, std::ptr::null(), r.as_ptr().cast(), RECT.as_ptr());
        let mut out = [0f64; 4];
        send(v, "getValue:", &[out.as_mut_ptr() as usize]);
        assert_eq!(out, r);
        assert_eq!(string(send(v, "description", &[])).as_deref(), Some("NSRect: {{1, 2}, {30, 40}}"));
        let small = with_range(NIL, std::ptr::null(), NSRange { location: 3, length: 4 });
        assert!(!asks(v, "isEqual:", &[small as usize]));
        assert!(asks(small, "isEqual:", &[with_range(NIL, std::ptr::null(), NSRange { location: 3, length: 4 }) as usize]));
        let n = send(class("NSNumber"), "numberWithInteger:", &[5]);
        assert!(is_a(n, "NSValue"));
        assert!(asks(n, "isEqual:", &[send(class("NSNumber"), "numberWithInteger:", &[5]) as usize]));
    }

    #[test]
    fn core_foundation_counts_objects_too() {
        use obuntu_abi_darwin::sysctl::{cf_release, cf_retain};
        crate::init_foundation_classes();
        let o = send(send(class("NSObject"), "alloc", &[]), "init", &[]);
        let weak = Weak::new(o);
        cf_retain(o);
        obuntu_abi_objc::dispatch::objc_release(o);
        assert!(pooled(|| weak.get() == o), "it is still kept");
        cf_release(o);
        assert!(weak.get().is_null());
    }
}
