//! Core Foundation's functions that are the same as a method of Foundation's. Its objects
//! are taken by the methods as well (see `toll_free`), so these only pass things on.

use crate::support::*;
use crate::toll_free::Ref;
use obuntu_abi_darwin::cf_extra::{cf_equal, CfRange};
use obuntu_abi_darwin::guest_call::call_c;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};

const NONE: CfRange = CfRange { location: -1, length: 0 };
fn at(o: Ref, m: &str, a: &[usize]) -> Id {
    if o.is_null() { NIL } else { send(o as Id, m, a) }
}
/// For functions that say Create or Copy, whose result is the caller's to release.
fn given(o: Id) -> Id {
    objc_retain(o)
}
fn new(name: &str) -> Id {
    send(send(class(name), "alloc", &[]), "init", &[])
}
fn said(s: Ref) -> String {
    string(s as Id).unwrap_or_default()
}
fn made(s: &str) -> Id {
    crate::strings::nsstring_from_str(s)
}
fn whole(r: CfRange, of: usize) -> std::ops::Range<usize> {
    let from = (r.location.max(0) as usize).min(of);
    from..from.saturating_add(r.length.max(0) as usize).min(of)
}
fn count(o: Ref) -> usize {
    at(o, "count", &[]) as usize
}
fn items(a: Ref, r: CfRange) -> Vec<Id> {
    whole(r, count(a)).map(|i| at(a, "objectAtIndex:", &[i])).collect()
}
fn order(o: std::cmp::Ordering) -> isize {
    o as isize
}

// ---------------------------------------------------------------- Arrays

extern "C" fn array_insert(a: Id, i: isize, v: Ref) {
    at(a, "insertObject:atIndex:", &[v as usize, i.max(0) as usize]);
}
extern "C" fn array_values(a: Ref, r: CfRange, out: *mut Id) {
    for (i, v) in items(a, r).into_iter().enumerate() {
        unsafe { *out.add(i) = v };
    }
}
fn places(a: Ref, r: CfRange, v: Ref) -> Vec<isize> {
    let from = r.location.max(0);
    items(a, r).into_iter().enumerate().filter(|(_, o)| *o as Ref == v || cf_equal(*o, v)).map(|(i, _)| from + i as isize).collect()
}
extern "C" fn array_first(a: Ref, r: CfRange, v: Ref) -> isize {
    places(a, r, v).first().copied().unwrap_or(-1)
}
extern "C" fn array_last(a: Ref, r: CfRange, v: Ref) -> isize {
    places(a, r, v).last().copied().unwrap_or(-1)
}
extern "C" fn array_times(a: Ref, r: CfRange, v: Ref) -> isize {
    places(a, r, v).len() as isize
}
extern "C" fn mutable_copy(_: Ref, _capacity: isize, o: Ref) -> Id {
    at(o, "mutableCopy", &[])
}
extern "C" fn copy(_: Ref, o: Ref) -> Id {
    at(o, "copy", &[])
}
extern "C" fn array_exchange(a: Id, i: isize, k: isize) {
    at(a, "exchangeObjectAtIndex:withObjectAtIndex:", &[i as usize, k as usize]);
}
fn put(a: Id, r: std::ops::Range<usize>, new: &[Id]) {
    new.iter().for_each(|&v| {
        objc_retain(v);
    });
    for _ in r.clone() {
        at(a, "removeObjectAtIndex:", &[r.start]);
    }
    for (i, &v) in new.iter().enumerate() {
        at(a, "insertObject:atIndex:", &[v as usize, r.start + i]);
        obuntu_abi_objc::dispatch::objc_release(v);
    }
}
extern "C" fn array_replace(a: Id, r: CfRange, new: *const Id, n: isize) {
    let new = if new.is_null() || n <= 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(new, n as usize) } };
    put(a, whole(r, count(a)), new);
}
fn compared(f: usize, a: Id, b: Id, context: u64) -> std::cmp::Ordering {
    (call_c(f, &[a as u64, b as u64, context]) as isize).cmp(&0)
}
extern "C" fn array_sort(a: Id, r: CfRange, f: usize, context: u64) {
    let mut all = items(a, r);
    all.sort_by(|&x, &y| compared(f, x, y, context));
    put(a, whole(r, count(a)), &all);
}
extern "C" fn array_append(a: Id, other: Ref, r: CfRange) {
    for v in items(other, r) {
        at(a, "addObject:", &[v as usize]);
    }
}
extern "C" fn array_search(a: Ref, r: CfRange, v: Id, f: usize, context: u64) -> isize {
    let all = items(a, r);
    r.location + all.binary_search_by(|&x| compared(f, x, v, context)).unwrap_or_else(|i| i) as isize
}

// ---------------------------------------------------------------- Dictionaries and sets

extern "C" fn dict_has(d: Ref, k: Ref) -> isize {
    !at(d, "objectForKey:", &[k as usize]).is_null() as isize
}
extern "C" fn dict_times(d: Ref, v: Ref) -> isize {
    list(at(d, "allValues", &[])).into_iter().filter(|&o| o as Ref == v || cf_equal(o, v)).count() as isize
}
extern "C" fn dict_has_value(d: Ref, v: Ref) -> bool {
    dict_times(d, v) > 0
}
extern "C" fn dict_key(d: Ref, k: Ref, out: *mut Id) -> bool {
    let own = list(at(d, "allKeys", &[])).into_iter().find(|&o| o as Ref == k || cf_equal(o, k));
    if let Some(o) = own.filter(|_| !out.is_null()) {
        unsafe { *out = o };
    }
    own.is_some()
}
extern "C" fn set_apply(s: Ref, f: usize, context: u64) {
    for v in list(at(s, "allObjects", &[])) {
        call_c(f, &[v as u64, context]);
    }
}
extern "C" fn set_value(s: Ref, v: Ref) -> Id {
    at(s, "member:", &[v as usize])
}
extern "C" fn set_value_if(s: Ref, v: Ref, out: *mut Id) -> bool {
    let own = set_value(s, v);
    if !own.is_null() && !out.is_null() {
        unsafe { *out = own };
    }
    !own.is_null()
}
extern "C" fn set_set(s: Id, v: Ref) {
    at(s, "removeObject:", &[v as usize]);
    at(s, "addObject:", &[v as usize]);
}
extern "C" fn set_replace(s: Id, v: Ref) {
    if !set_value(s, v).is_null() {
        set_set(s, v);
    }
}

// ---------------------------------------------------------------- Data

extern "C" fn data_length(d: Id, n: isize) {
    at(d, "setLength:", &[n.max(0) as usize]);
}
extern "C" fn data_replace(d: Id, r: CfRange, bytes: *const u8, n: isize) {
    at(d, "replaceBytesInRange:withBytes:length:", &[r.location as usize, r.length as usize, bytes as usize, n as usize]);
}
extern "C" fn data_delete(d: Id, r: CfRange) {
    data_replace(d, r, std::ptr::null(), 0);
}
extern "C" fn data_find(d: Ref, what: Ref, r: CfRange, options: usize) -> CfRange {
    let read = |o: Ref| crate::values::nsdata_to_vec(o).unwrap_or_default();
    let (all, what) = (read(d), read(what));
    let r = whole(r, all.len());
    if what.is_empty() || r.len() < what.len() {
        return NONE;
    }
    let (from, end) = (r.start, r.len() - what.len());
    let is = |i: &usize| all[from + i..].starts_with(&what);
    const BACKWARDS: usize = 1;
    const ANCHORED: usize = 2;
    let found = match (options & BACKWARDS != 0, options & ANCHORED != 0) {
        (false, true) => Some(0).filter(is),
        (true, true) => Some(end).filter(is),
        (false, false) => (0..=end).find(is),
        (true, false) => (0..=end).rev().find(is),
    };
    found.map_or(NONE, |i| CfRange { location: (from + i) as isize, length: what.len() as isize })
}

// ---------------------------------------------------------------- Strings

use crate::encodings::ENCODINGS;
const UTF8: u32 = 0x0800_0100;
const NO_ENCODING: u32 = u32::MAX;
pub(crate) extern "C" fn to_ns_encoding(e: u32) -> usize {
    ENCODINGS.iter().find(|x| x.0 == e).map_or(0x8000_0000 | e as usize, |x| x.1)
}
extern "C" fn from_ns_encoding(e: usize) -> u32 {
    ENCODINGS.iter().find(|x| x.1 == e).map_or(if e & 0x8000_0000 != 0 { e as u32 & 0x7fff_ffff } else { NO_ENCODING }, |x| x.0)
}
extern "C" fn encoding_name(e: u32) -> Id {
    ENCODINGS.iter().find(|x| x.0 == e).map_or(NIL, |x| text(x.2))
}
extern "C" fn encoding_named(name: Ref) -> u32 {
    let name = said(name).to_lowercase();
    let name = match name.as_str() {
        "utf8" => "utf-8",
        "ascii" => "us-ascii",
        "latin1" => "iso-8859-1",
        n => n,
    };
    ENCODINGS.iter().find(|x| x.2 == name).map_or(NO_ENCODING, |x| x.0)
}
extern "C" fn has_encoding(e: u32) -> bool {
    ENCODINGS.iter().any(|x| x.0 == e) && !at(text("a"), "dataUsingEncoding:", &[to_ns_encoding(e)]).is_null()
}
extern "C" fn system_encoding() -> u32 {
    0
}
extern "C" fn smallest_encoding(s: Ref) -> u32 {
    if said(s).is_ascii() { 0x0600 } else { UTF8 }
}
extern "C" fn external_form(_: Ref, s: Ref, e: u32, loss: u8) -> Id {
    given(at(s, "dataUsingEncoding:allowLossyConversion:", &[to_ns_encoding(e), (loss != 0) as usize]))
}
extern "C" fn from_external_form(_: Ref, d: Ref, e: u32) -> Id {
    send(send(class("NSString"), "alloc", &[]), "initWithData:encoding:", &[d as usize, to_ns_encoding(e)])
}

/// Changes the text of a string that can be changed.
fn change(s: Id, f: impl FnOnce(String) -> String) {
    let new = f(said(s));
    at(s, "setString:", &[text(&new) as usize]);
}
fn change_units(s: Id, r: CfRange, new: &str) {
    change(s, |t| {
        let mut all: Vec<u16> = t.encode_utf16().collect();
        let r = whole(r, all.len());
        all.splice(r, new.encode_utf16());
        String::from_utf16_lossy(&all)
    });
}
extern "C-unwind" fn append_c(s: Id, c: *const c_char, e: u32) {
    if !c.is_null() {
        let bytes = unsafe { std::ffi::CStr::from_ptr(c) }.to_bytes();
        let d = objc_autorelease(crate::values::nsdata_from_bytes(bytes));
        let more = objc_autorelease(from_external_form(std::ptr::null(), d, e));
        at(s, "appendString:", &[more as usize]);
    }
}
extern "C" fn append_units(s: Id, c: *const u16, n: isize) {
    if !c.is_null() && n > 0 {
        let more = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(c, n as usize) });
        at(s, "appendString:", &[text(&more) as usize]);
    }
}
extern "C" fn insert(s: Id, i: isize, new: Ref) {
    change_units(s, CfRange { location: i, length: 0 }, &said(new));
}
extern "C" fn delete(s: Id, r: CfRange) {
    change_units(s, r, "");
}
extern "C" fn replace(s: Id, r: CfRange, new: Ref) {
    change_units(s, r, &said(new));
}
extern "C" fn replace_all(s: Id, new: Ref) {
    change(s, |_| said(new));
}
extern "C" fn find_and_replace(s: Id, what: Ref, new: Ref, r: CfRange, options: usize) -> isize {
    use obuntu_abi_objc::runtime::{class_getMethodImplementation, object_getClass};
    let sel = obuntu_abi_objc::selector::intern_sel("replaceOccurrencesOfString:withString:options:range:");
    let f = class_getMethodImplementation(object_getClass(s), sel);
    if f.is_null() {
        return 0;
    }
    let f: extern "C-unwind" fn(Id, Sel, Ref, Ref, usize, CfRange) -> isize = unsafe { std::mem::transmute(f) };
    f(s, sel, what, new, options, r)
}
extern "C" fn trim_space(s: Id) {
    change(s, |t| t.trim().into());
}
extern "C" fn trim(s: Id, off: Ref) {
    let off = said(off);
    change(s, |t| if off.is_empty() { t } else { t.trim_start_matches(&off).trim_end_matches(&off).into() });
}
extern "C" fn pad(s: Id, with: Ref, length: isize, from: isize) {
    let (with, n): (Vec<u16>, usize) = (said(with).encode_utf16().collect(), length.max(0) as usize);
    change(s, |t| {
        let mut all: Vec<u16> = t.encode_utf16().take(n).collect();
        let more = n - all.len();
        if !with.is_empty() {
            all.extend(with.iter().cycle().skip(from.max(0) as usize % with.len()).take(more));
        }
        String::from_utf16_lossy(&all)
    });
}
fn change_by(s: Id, m: &str) {
    let new = at(s, m, &[]);
    at(s, "setString:", &[new as usize]);
}
extern "C" fn upper(s: Id, _locale: Ref) {
    change_by(s, "uppercaseString");
}
extern "C" fn lower(s: Id, _locale: Ref) {
    change_by(s, "lowercaseString");
}
extern "C" fn capitals(s: Id, _locale: Ref) {
    change_by(s, "capitalizedString");
}
extern "C" fn normalize(s: Id, form: isize) {
    let of = ["decomposedStringWithCanonicalMapping", "decomposedStringWithCompatibilityMapping", "precomposedStringWithCanonicalMapping", "precomposedStringWithCompatibilityMapping"];
    if let Some(m) = of.get(form as usize) {
        change_by(s, m);
    }
}
extern "C" fn fold(s: Id, options: usize, _locale: Ref) {
    let new = at(s, "stringByFoldingWithOptions:locale:", &[options, 0]);
    at(s, "setString:", &[new as usize]);
}
extern "C" fn int_value(s: Ref) -> i32 {
    double_value(s).trunc().clamp(i32::MIN as f64, i32::MAX as f64) as i32
}
extern "C" fn double_value(s: Ref) -> f64 {
    let t = said(s);
    let t = t.trim_start();
    // The longest start of it that is a number.
    let end = t.find(|c: char| !matches!(c, '0'..='9' | '.' | '-' | '+' | 'e' | 'E')).unwrap_or(t.len());
    (0..=end).rev().find_map(|n| t.get(..n)?.parse().ok()).unwrap_or(0.0)
}
extern "C" fn join(_: Ref, all: Ref, between: Ref) -> Id {
    given(at(all, "componentsJoinedByString:", &[between as usize]))
}
extern "C" fn split(_: Ref, s: Ref, at_: Ref) -> Id {
    given(at(s, "componentsSeparatedByString:", &[at_ as usize]))
}
/// The line or the paragraph a range is in: its start, its end and the end without the break.
fn bounds(s: Ref, r: CfRange, breaks: &[u16], out: [*mut isize; 3]) {
    let all: Vec<u16> = said(s).encode_utf16().collect();
    let r = whole(r, all.len());
    let ends = |i: usize| breaks.contains(&all[i]) && !(all[i] == 13 && all.get(i + 1) == Some(&10));
    let begin = (0..r.start).rev().find(|&i| ends(i)).map_or(0, |i| i + 1);
    let last = r.end.max(r.start + 1).saturating_sub(1);
    let at = (last..all.len()).find(|&i| ends(i));
    let end = at.map_or(all.len(), |i| i + 1);
    let text = at.map_or(all.len(), |i| if all[i] == 10 && i > begin && all[i - 1] == 13 { i - 1 } else { i });
    for (p, v) in out.into_iter().zip([begin, end, text]) {
        if !p.is_null() {
            unsafe { *p = v as isize };
        }
    }
}
extern "C" fn line_bounds(s: Ref, r: CfRange, begin: *mut isize, end: *mut isize, text: *mut isize) {
    bounds(s, r, &[10, 13, 0x85, 0x2028, 0x2029], [begin, end, text]);
}
extern "C" fn paragraph_bounds(s: Ref, r: CfRange, begin: *mut isize, end: *mut isize, text: *mut isize) {
    bounds(s, r, &[10, 13, 0x2029], [begin, end, text]);
}

// ---------------------------------------------------------------- Numbers and dates

extern "C" fn number_type(n: Ref) -> isize {
    const INT64: isize = 4;
    const DOUBLE: isize = 6;
    const CHAR: isize = 7;
    match crate::values::nsnumber_to_val(n) {
        Some(crate::values::NumberVal::Double(_)) => DOUBLE,
        Some(crate::values::NumberVal::Bool(_)) => CHAR,
        _ => INT64,
    }
}
extern "C" fn number_size(n: Ref) -> isize {
    if number_type(n) == 7 { 1 } else { 8 }
}
extern "C" fn number_compare(a: Ref, b: Ref, _: Ref) -> isize {
    at(a, "compare:", &[b as usize]) as isize
}
fn seconds(d: Ref) -> f64 {
    obuntu_abi_darwin::cf_fd::cf_date_get_absolute_time(d)
}
extern "C" fn date_compare(a: Ref, b: Ref, _: Ref) -> isize {
    order(seconds(a).total_cmp(&seconds(b)))
}
extern "C" fn date_since(a: Ref, b: Ref) -> f64 {
    seconds(a) - seconds(b)
}

// ---------------------------------------------------------------- Errors

extern "C" fn error_new(_: Ref, domain: Ref, code: isize, info: Ref) -> Id {
    given(send(class("NSError"), "errorWithDomain:code:userInfo:", &[domain as usize, code as usize, info as usize]))
}
extern "C" fn error_with(a: Ref, domain: Ref, code: isize, keys: *const Id, values: *const Id, n: isize) -> Id {
    let info = objc_autorelease(new("NSMutableDictionary"));
    for i in 0..n.max(0) as usize {
        let (k, v) = unsafe { (*keys.add(i), *values.add(i)) };
        send(info, "setObject:forKey:", &[v as usize, k as usize]);
    }
    error_new(a, domain, code, info)
}
extern "C" fn error_reason(e: Ref) -> Id {
    given(at(e, "localizedFailureReason", &[]))
}
extern "C" fn error_advice(e: Ref) -> Id {
    given(at(e, "localizedRecoverySuggestion", &[]))
}

// ---------------------------------------------------------------- Addresses

fn part(u: Ref, m: &str) -> Id {
    given(at(u, m, &[]))
}
extern "C" fn url_base(u: Ref) -> Id {
    at(u, "baseURL", &[])
}
extern "C" fn url_host(u: Ref) -> Id {
    part(u, "host")
}
extern "C" fn url_port(u: Ref) -> i32 {
    let p = at(u, "port", &[]);
    if p.is_null() { -1 } else { send(p, "intValue", &[]) as i32 }
}
extern "C" fn url_query(u: Ref, _leave: Ref) -> Id {
    part(u, "query")
}
extern "C" fn url_fragment(u: Ref, _leave: Ref) -> Id {
    part(u, "fragment")
}
extern "C" fn url_user(u: Ref) -> Id {
    part(u, "user")
}
extern "C" fn url_password(u: Ref) -> Id {
    part(u, "password")
}
extern "C" fn url_extension(u: Ref) -> Id {
    let e = at(u, "pathExtension", &[]);
    if at(e, "length", &[]).is_null() { NIL } else { given(e) }
}
extern "C" fn url_without_extension(_: Ref, u: Ref) -> Id {
    part(u, "URLByDeletingPathExtension")
}
extern "C" fn url_with_extension(_: Ref, u: Ref, e: Ref) -> Id {
    given(at(u, "URLByAppendingPathExtension:", &[e as usize]))
}
fn address(u: Ref) -> String {
    said(at(u, "absoluteString", &[]))
}
extern "C" fn url_data(_: Ref, u: Ref, _: u32, _: bool) -> Id {
    crate::values::nsdata_from_bytes(address(u).as_bytes())
}
extern "C" fn url_bytes(u: Ref, out: *mut u8, room: isize) -> isize {
    let a = address(u);
    if !out.is_null() {
        if (room as usize) < a.len() {
            return -1;
        }
        unsafe { std::ptr::copy_nonoverlapping(a.as_ptr(), out, a.len()) };
    }
    a.len() as isize
}
extern "C" fn url_from_bytes(_: Ref, bytes: *const u8, n: isize, _: u32, base: Ref) -> Id {
    if bytes.is_null() {
        return NIL;
    }
    let s = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(bytes, n.max(0) as usize) });
    given(send(class("NSURL"), "URLWithString:relativeToURL:", &[text(&s) as usize, base as usize]))
}
/// An address without its scheme, and what of it is before the path.
fn after_scheme(u: Ref) -> Option<(String, Option<String>)> {
    let a = address(u);
    let rest = a.split_once(':')?.1.to_owned();
    let place = rest.strip_prefix("//").map(|r| r.split(['/', '?', '#']).next().unwrap_or("").to_owned());
    Some((rest, place))
}
extern "C" fn url_net_location(u: Ref) -> Id {
    after_scheme(u).and_then(|a| a.1).filter(|p| !p.is_empty()).map_or(NIL, |p| made(&p))
}
extern "C" fn url_specifier(u: Ref) -> Id {
    let Some((rest, place)) = after_scheme(u) else { return NIL };
    match place {
        // In an address with parts it is what comes after the path.
        Some(p) => rest[2 + p.len()..].find(['?', '#']).map_or(NIL, |i| made(&rest[2 + p.len() + i..])),
        None => made(&rest),
    }
}
extern "C" fn url_has_parts(u: Ref) -> bool {
    after_scheme(u).is_none_or(|(rest, _)| rest.starts_with('/'))
}
extern "C" fn escape(_: Ref, s: Ref, leave: Ref, also: Ref, _: u32) -> Id {
    let (leave, also) = (said(leave), said(also));
    let mut out = String::new();
    for c in said(s).chars() {
        let legal = c.is_ascii_alphanumeric() || "-_.!~*'();/?:@&=+$,#[]".contains(c);
        if leave.contains(c) || legal && c != '#' && c != '[' && c != ']' && !also.contains(c) {
            out.push(c);
        } else {
            let mut b = [0; 4];
            c.encode_utf8(&mut b).bytes().for_each(|b| out.push_str(&format!("%{b:02X}")));
        }
    }
    made(&out)
}
extern "C" fn unescape(_: Ref, s: Ref, leave: Ref) -> Id {
    let t = said(s);
    // Without a set nothing is replaced; an empty one leaves nothing.
    if leave.is_null() {
        return made(&t);
    }
    let (leave, b) = (said(leave), t.as_bytes());
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let code = (b[i] == b'%').then(|| t.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        match code {
            Some(c) if !(c.is_ascii() && leave.contains(c as char)) => {
                out.push(c);
                i += 3;
            }
            _ => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_or(NIL, |s| made(&s))
}

// ---------------------------------------------------------------- Property lists

extern "C" fn plist_data(_: Ref, p: Ref, format: usize, options: usize, error: *mut Id) -> Id {
    let sel = "dataWithPropertyList:format:options:error:";
    let d = send(class("NSPropertyListSerialization"), sel, &[p as usize, format, options, error as usize]);
    if d.is_null() && !error.is_null() {
        objc_retain(unsafe { *error });
    }
    given(d)
}
const XML: usize = 100;
extern "C" fn plist_xml(a: Ref, p: Ref) -> Id {
    plist_data(a, p, XML, 0, std::ptr::null_mut())
}
extern "C" fn plist_valid(p: Ref, format: usize) -> bool {
    asks(class("NSPropertyListSerialization"), "propertyList:isValidForFormat:", &[p as usize, format])
}
fn plist_read(d: Ref, options: usize) -> Id {
    given(send(class("NSPropertyListSerialization"), "propertyListWithData:options:format:error:", &[d as usize, options, 0, 0]))
}
extern "C" fn plist_from_xml(_: Ref, d: Ref, options: usize, error: *mut Id) -> Id {
    let p = plist_read(d, options);
    if !error.is_null() {
        unsafe { *error = if p.is_null() { made("The property list cannot be read.") } else { NIL } };
    }
    p
}
extern "C" fn plist_copy(a: Ref, p: Ref, options: usize) -> Id {
    let d = objc_autorelease(plist_data(a, p, 200, 0, std::ptr::null_mut()));
    if d.is_null() { NIL } else { plist_read(d, options) }
}

// ---------------------------------------------------------------- Dates and numbers as text

extern "C" fn date_format_new(_: Ref, locale: Ref, date: usize, time: usize) -> Id {
    let f = new("NSDateFormatter");
    if !locale.is_null() {
        send(f, "setLocale:", &[locale as usize]);
    }
    send(f, "setDateStyle:", &[date]);
    send(f, "setTimeStyle:", &[time]);
    f
}
extern "C" fn date_format_set(f: Id, s: Ref) {
    send(f, "setDateFormat:", &[s as usize]);
}
extern "C" fn date_format_get(f: Id) -> Id {
    send(f, "dateFormat", &[])
}
extern "C" fn date_text(_: Ref, f: Id, d: Ref) -> Id {
    given(send(f, "stringFromDate:", &[d as usize]))
}
extern "C" fn time_text(a: Ref, f: Id, at_: f64) -> Id {
    date_text(a, f, objc_autorelease(crate::url_date::nsdate_from_reference(at_)))
}
extern "C" fn date_from_text(_: Ref, f: Id, s: Ref, _: *mut CfRange) -> Id {
    given(send(f, "dateFromString:", &[s as usize]))
}
extern "C" fn number_format_new(_: Ref, locale: Ref, style: usize) -> Id {
    let f = new("NSNumberFormatter");
    if !locale.is_null() {
        send(f, "setLocale:", &[locale as usize]);
    }
    send(f, "setNumberStyle:", &[style]);
    f
}
extern "C" fn number_format_set(f: Id, s: Ref) {
    send(f, "setPositiveFormat:", &[s as usize]);
}
extern "C" fn number_text(_: Ref, f: Id, n: Ref) -> Id {
    given(send(f, "stringFromNumber:", &[n as usize]))
}
extern "C" fn value_text(a: Ref, f: Id, kind: isize, value: Ref) -> Id {
    let n = objc_autorelease(obuntu_abi_darwin::cf::cf_number_create(a, kind, value));
    number_text(a, f, n)
}
extern "C" fn number_from_text(_: Ref, f: Id, s: Ref, _: *mut CfRange, _options: usize) -> Id {
    given(send(f, "numberFromString:", &[s as usize]))
}
extern "C" fn calendar_current() -> Id {
    given(send(class("NSCalendar"), "currentCalendar", &[]))
}

// ---------------------------------------------------------------- Bundles and the rest

extern "C" fn bundle_resource(b: Ref, name: Ref, kind: Ref, folder: Ref) -> Id {
    given(at(b, "URLForResource:withExtension:subdirectory:", &[name as usize, kind as usize, folder as usize]))
}
extern "C" fn bundle_localized(b: Ref, key: Ref, usual: Ref, table: Ref) -> Id {
    given(at(b, "localizedStringForKey:value:table:", &[key as usize, usual as usize, table as usize]))
}
extern "C" fn bundle_localizations(b: Ref) -> Id {
    part(b, "localizations")
}
extern "C" fn bundle_load(b: Ref) -> bool {
    asks(b as Id, "load", &[])
}
/// `1.2.3` as one number, the way versions are kept in resources: `0x01238000`.
extern "C" fn bundle_version(b: Ref) -> u32 {
    let v = said(at(b, "objectForInfoDictionaryKey:", &[text("CFBundleVersion") as usize]));
    let mut n = v.split('.').map(|p| p.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u32>().unwrap_or(0));
    let mut next = || n.next().unwrap_or(0);
    let (major, minor, fix) = (next(), next(), next());
    (major / 10 % 10) << 28 | (major % 10) << 24 | minor.min(9) << 20 | fix.min(9) << 16 | 0x8000
}
extern "C" fn show(o: Ref) {
    let d = obuntu_abi_darwin::cf_extra::cf_copy_description(o);
    eprintln!("{}", said(d));
    obuntu_abi_darwin::sysctl::cf_release(d);
}
extern "C" fn allocator_of(_: Ref) -> Ref {
    std::ptr::null()
}
extern "C" fn itself(o: Ref) -> Ref {
    o
}
#[allow(clippy::too_many_arguments)]
extern "C" fn uuid_of(_: Ref, a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8, i: u8, j: u8, k: u8, l: u8, m: u8, n: u8, o: u8, p: u8) -> Id {
    let bytes = obuntu_abi_darwin::cf_extra::CfUuidBytes { bytes: [a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p] };
    obuntu_abi_darwin::cf_extra::cf_uuid_create_from_bytes(std::ptr::null(), bytes)
}
extern "C" fn charset_has(c: Ref, unit: u16) -> bool {
    obuntu_abi_darwin::cf_fd::cf_character_set_is_long_char_member(c, unit as u32)
}
extern "C" fn charset_of(_: Ref, s: Ref) -> Id {
    given(send(class("NSCharacterSet"), "characterSetWithCharactersInString:", &[s as usize]))
}
extern "C" fn charset_other(_: Ref, c: Ref) -> Id {
    part(c, "invertedSet")
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let all: &[(&'static str, *const c_void)] = &[
        ("_CFArrayInsertValueAtIndex", array_insert as P),
        ("_CFArrayGetValues", array_values as P),
        ("_CFArrayGetFirstIndexOfValue", array_first as P),
        ("_CFArrayGetLastIndexOfValue", array_last as P),
        ("_CFArrayGetCountOfValue", array_times as P),
        ("_CFArrayCreateMutableCopy", mutable_copy as P),
        ("_CFArrayExchangeValuesAtIndices", array_exchange as P),
        ("_CFArrayReplaceValues", array_replace as P),
        ("_CFArraySortValues", array_sort as P),
        ("_CFArrayAppendArray", array_append as P),
        ("_CFArrayBSearchValues", array_search as P),
        ("_CFDictionaryGetCountOfKey", dict_has as P),
        ("_CFDictionaryGetCountOfValue", dict_times as P),
        ("_CFDictionaryContainsValue", dict_has_value as P),
        ("_CFDictionaryGetKeyIfPresent", dict_key as P),
        ("_CFSetApplyFunction", set_apply as P),
        ("_CFSetGetValue", set_value as P),
        ("_CFSetGetValueIfPresent", set_value_if as P),
        ("_CFSetCreateCopy", copy as P),
        ("_CFSetCreateMutableCopy", mutable_copy as P),
        ("_CFSetSetValue", set_set as P),
        ("_CFSetReplaceValue", set_replace as P),
        ("_CFDataCreateCopy", copy as P),
        ("_CFDataCreateMutableCopy", mutable_copy as P),
        ("_CFDataSetLength", data_length as P),
        ("_CFDataReplaceBytes", data_replace as P),
        ("_CFDataDeleteBytes", data_delete as P),
        ("_CFDataFind", data_find as P),
        ("_CFStringAppendCString", append_c as P),
        ("_CFStringAppendCharacters", append_units as P),
        ("_CFStringInsert", insert as P),
        ("_CFStringDelete", delete as P),
        ("_CFStringReplace", replace as P),
        ("_CFStringReplaceAll", replace_all as P),
        ("_CFStringFindAndReplace", find_and_replace as P),
        ("_CFStringTrimWhitespace", trim_space as P),
        ("_CFStringTrim", trim as P),
        ("_CFStringPad", pad as P),
        ("_CFStringUppercase", upper as P),
        ("_CFStringLowercase", lower as P),
        ("_CFStringCapitalize", capitals as P),
        ("_CFStringNormalize", normalize as P),
        ("_CFStringFold", fold as P),
        ("_CFStringGetIntValue", int_value as P),
        ("_CFStringGetDoubleValue", double_value as P),
        ("_CFStringCreateByCombiningStrings", join as P),
        ("_CFStringCreateArrayBySeparatingStrings", split as P),
        ("_CFStringGetLineBounds", line_bounds as P),
        ("_CFStringGetParagraphBounds", paragraph_bounds as P),
        ("_CFStringCreateExternalRepresentation", external_form as P),
        ("_CFStringCreateFromExternalRepresentation", from_external_form as P),
        ("_CFStringIsEncodingAvailable", has_encoding as P),
        ("_CFStringGetSystemEncoding", system_encoding as P),
        ("_CFStringGetSmallestEncoding", smallest_encoding as P),
        ("_CFStringGetFastestEncoding", smallest_encoding as P),
        ("_CFStringConvertEncodingToNSStringEncoding", to_ns_encoding as P),
        ("_CFStringConvertNSStringEncodingToEncoding", from_ns_encoding as P),
        ("_CFStringConvertEncodingToIANACharSetName", encoding_name as P),
        ("_CFStringConvertIANACharSetNameToEncoding", encoding_named as P),
        ("_CFNumberGetType", number_type as P),
        ("_CFNumberGetByteSize", number_size as P),
        ("_CFNumberCompare", number_compare as P),
        ("_CFDateCompare", date_compare as P),
        ("_CFDateGetTimeIntervalSinceDate", date_since as P),
        ("_CFErrorCreate", error_new as P),
        ("_CFErrorCreateWithUserInfoKeysAndValues", error_with as P),
        ("_CFErrorCopyFailureReason", error_reason as P),
        ("_CFErrorCopyRecoverySuggestion", error_advice as P),
        ("_CFURLGetBaseURL", url_base as P),
        ("_CFURLCopyHostName", url_host as P),
        ("_CFURLGetPortNumber", url_port as P),
        ("_CFURLCopyQueryString", url_query as P),
        ("_CFURLCopyFragment", url_fragment as P),
        ("_CFURLCopyUserName", url_user as P),
        ("_CFURLCopyPassword", url_password as P),
        ("_CFURLCopyPathExtension", url_extension as P),
        ("_CFURLCreateCopyDeletingPathExtension", url_without_extension as P),
        ("_CFURLCreateCopyAppendingPathExtension", url_with_extension as P),
        ("_CFURLCreateData", url_data as P),
        ("_CFURLGetBytes", url_bytes as P),
        ("_CFURLCreateWithBytes", url_from_bytes as P),
        ("_CFURLCopyNetLocation", url_net_location as P),
        ("_CFURLCopyResourceSpecifier", url_specifier as P),
        ("_CFURLCanBeDecomposed", url_has_parts as P),
        ("_CFURLCreateStringByAddingPercentEscapes", escape as P),
        ("_CFURLCreateStringByReplacingPercentEscapes", unescape as P),
        ("_CFURLCreateStringByReplacingPercentEscapesUsingEncoding", unescape as P),
        ("_CFPropertyListCreateData", plist_data as P),
        ("_CFPropertyListCreateXMLData", plist_xml as P),
        ("_CFPropertyListCreateFromXMLData", plist_from_xml as P),
        ("_CFPropertyListCreateDeepCopy", plist_copy as P),
        ("_CFPropertyListIsValid", plist_valid as P),
        ("_CFDateFormatterCreate", date_format_new as P),
        ("_CFDateFormatterSetFormat", date_format_set as P),
        ("_CFDateFormatterGetFormat", date_format_get as P),
        ("_CFDateFormatterCreateStringWithDate", date_text as P),
        ("_CFDateFormatterCreateStringWithAbsoluteTime", time_text as P),
        ("_CFDateFormatterCreateDateFromString", date_from_text as P),
        ("_CFNumberFormatterCreate", number_format_new as P),
        ("_CFNumberFormatterSetFormat", number_format_set as P),
        ("_CFNumberFormatterCreateStringWithNumber", number_text as P),
        ("_CFNumberFormatterCreateStringWithValue", value_text as P),
        ("_CFNumberFormatterCreateNumberFromString", number_from_text as P),
        ("_CFCalendarCopyCurrent", calendar_current as P),
        ("_CFBundleCopyResourceURL", bundle_resource as P),
        ("_CFBundleCopyLocalizedString", bundle_localized as P),
        ("_CFBundleCopyBundleLocalizations", bundle_localizations as P),
        ("_CFBundleLoadExecutable", bundle_load as P),
        ("_CFBundleGetVersionNumber", bundle_version as P),
        ("_CFShow", show as P),
        ("_CFShowStr", show as P),
        ("_CFGetAllocator", allocator_of as P),
        ("_CFMakeCollectable", itself as P),
        ("_CFUUIDCreateWithBytes", uuid_of as P),
        ("_CFCharacterSetIsCharacterMember", charset_has as P),
        ("_CFCharacterSetCreateWithCharactersInString", charset_of as P),
        ("_CFCharacterSetCreateInvertedSet", charset_other as P),
    ];
    for &(name, f) in all {
        syms.insert(name, f as usize);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_darwin::{cf_extra as cx, sysctl};

    fn range(location: isize, length: isize) -> CfRange {
        CfRange { location, length }
    }
    fn mutable(s: &str) -> Id {
        let m = cx::cf_string_create_mutable(std::ptr::null(), 0);
        sysctl::cf_string_append(m, text(s));
        m
    }

    #[test]
    fn arrays_are_sorted_and_searched() {
        crate::init_foundation_classes();
        extern "C" fn by_text(a: Id, b: Id, _: Ref) -> isize {
            order(said(a).cmp(&said(b)))
        }
        let a = mutable_copy(std::ptr::null(), 0, array(["c", "a", "b"].map(text).to_vec()));
        array_sort(a, range(0, 3), by_text as *const () as usize, 0);
        array_insert(a, 1, text("aa"));
        let all: Vec<String> = items(a, range(0, 9)).into_iter().map(|o| said(o)).collect();
        assert_eq!(all, ["a", "aa", "b", "c"]);
        assert_eq!(array_first(a, range(0, 4), text("b")), 2);
        assert_eq!(array_search(a, range(0, 4), text("bb"), by_text as *const () as usize, 0), 3);
        array_replace(a, range(1, 2), [text("z")].as_ptr(), 1);
        assert_eq!(said(at(a, "componentsJoinedByString:", &[text(",") as usize])), "a,z,c");
    }

    #[test]
    fn strings_are_changed_in_place() {
        crate::init_foundation_classes();
        let s = mutable("  Héllo wörld ");
        trim_space(s);
        upper(s, std::ptr::null());
        assert_eq!(said(s), "HÉLLO WÖRLD");
        fold(s, 129, std::ptr::null());
        replace(s, range(0, 1), text("J"));
        insert(s, 5, text(","));
        assert_eq!(said(s), "Jello, world");
        assert_eq!(find_and_replace(s, text("o"), text("0"), range(0, 12), 0), 2);
        assert_eq!(said(s), "Jell0, w0rld");
        assert_eq!((int_value(text(" 42abc")), double_value(text("2.5e1x"))), (42, 25.0));
        let (mut a, mut b, mut c) = (0, 0, 0);
        line_bounds(text("one\r\ntwo\nthree"), range(6, 0), &mut a, &mut b, &mut c);
        assert_eq!((a, b, c), (5, 9, 8));
        line_bounds(text("one\r\ntwo"), range(1, 0), &mut a, &mut b, &mut c);
        assert_eq!((a, b, c), (0, 5, 3));
        let d = external_form(std::ptr::null(), text("é"), 0x0201, 0);
        assert_eq!(crate::values::nsdata_to_vec(d), Some(vec![0xe9]));
        assert_eq!(said(from_external_form(std::ptr::null(), d, encoding_named(text("ISO-8859-1")))), "é");
    }

    #[test]
    fn addresses_are_taken_apart() {
        crate::init_foundation_classes();
        let u = crate::url::nsurl_from_string("https://me:pw@example.org:81/a/b.txt?q=1#top");
        assert_eq!([url_host(u), url_query(u, NIL), url_fragment(u, NIL), url_extension(u), url_net_location(u)].map(|s| said(s)), ["example.org", "q=1", "top", "txt", "me:pw@example.org:81"]);
        assert_eq!((url_port(u), url_has_parts(u)), (81, true));
        assert_eq!(said(escape(NIL, text("a b&ü"), NIL, text("&"), UTF8)), "a%20b%26%C3%BC");
        assert_eq!(said(unescape(NIL, text("a%20b%26"), text("&"))), "a b%26");
        let e = error_with(NIL, text("d"), 3, [text("NSLocalizedDescription")].as_ptr(), [text("no")].as_ptr(), 1);
        assert_eq!((said(cx::cf_error_copy_description(e)), cx::cf_error_get_code(e)), ("no".into(), 3));
        let p = objc_autorelease(plist_xml(NIL, array(vec![text("x")])));
        assert_eq!(said(at(plist_from_xml(NIL, p, 0, std::ptr::null_mut()), "firstObject", &[])), "x");
    }
}
