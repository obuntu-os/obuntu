//! `NSCoder`, `NSKeyedArchiver` and `NSKeyedUnarchiver`: graphs of objects as the property
//! lists macOS itself writes, so what an app saved there is read here and the other way round.

use crate::extras::raise;
use crate::support::*;
use crate::values::{nsdata_from_bytes, nsdata_to_vec};
use obuntu_abi_objc::runtime::{class_getName, objc_getClass, object_getClass, ObjcClass};
use obuntu_macho::PlistValue as V;
use std::collections::{BTreeMap, HashMap};
use std::ffi::{c_char, CStr, CString};

const NULL: &str = "$null";

fn name_of(c: Id) -> String {
    // SAFETY: a class's name is a string that stays.
    if c.is_null() { String::new() } else { unsafe { CStr::from_ptr(class_getName(c as *const ObjcClass)) }.to_string_lossy().into_owned() }
}
fn class_named(n: &str) -> Id {
    CString::new(n).map_or(NIL, |n| objc_getClass(n.as_ptr()) as Id)
}
fn key_of(k: Id) -> String {
    let k = string(k).unwrap_or_default();
    // The archive's own keys begin with one.
    if k.starts_with('$') { format!("${k}") } else { k }
}

// ---------------------------------------------------------------- Writing

#[derive(Default)]
struct Writer {
    objects: Vec<V>,
    /// Where each object went; kept until the end, so that no other takes its place in memory.
    places: HashMap<usize, u64>,
    kept: Vec<Held>,
    classes: HashMap<String, u64>,
    /// Objects being written, the last one innermost, and how many keys of its own each has.
    open: Vec<(u64, u64)>,
    top: BTreeMap<String, V>,
    unnamed: u64,
    delegate: usize,
    names: HashMap<usize, String>,
    into: Held,
    secure: bool,
    format: usize,
    done: bool,
}
const BINARY: usize = 200;
const XML: usize = 100;
static NAMES: std::sync::Mutex<Vec<(usize, String)>> = std::sync::Mutex::new(Vec::new());

fn w<R>(o: Id, f: impl FnOnce(&mut Writer) -> R) -> R {
    with::<Writer, _>(o, |w| {
        if w.objects.is_empty() {
            w.objects.push(V::String(NULL.into()));
            if w.format == 0 {
                w.format = BINARY;
            }
        }
        f(w)
    })
}
fn put(a: Id, key: String, v: V) {
    let done = w(a, |w| {
        if w.done {
            return true;
        }
        let at = w.open.last().map(|o| o.0);
        match at.map(|n| &mut w.objects[n as usize]) {
            Some(V::Dict(d)) => drop(d.insert(key, v)),
            _ => drop(w.top.insert(key, v)),
        }
        false
    });
    if done {
        raise("NSInvalidArchiveOperationException", "*** -[NSKeyedArchiver encodeObject:forKey:]: archive already finished, cannot encode anything more");
    }
}
fn next_key(a: Id) -> String {
    w(a, |w| {
        let n = match w.open.last_mut() {
            Some(o) => &mut o.1,
            None => &mut w.unnamed,
        };
        *n += 1;
        format!("${}", *n - 1)
    })
}
/// What a number of an app's is in the file.
fn number(o: Id) -> V {
    // SAFETY: a number's type is a string that stays.
    let kind = unsafe { CStr::from_ptr(send(o, "objCType", &[]) as *const c_char) }.to_bytes().first().copied();
    match kind {
        Some(b'd' | b'f') => V::Real(asks_real(o, "doubleValue")),
        Some(b'c' | b'B') if send(o, "integerValue", &[]) as usize <= 1 => V::Bool(asks(o, "boolValue", &[])),
        _ => V::Integer(send(o, "longLongValue", &[]) as i64),
    }
}
fn place_class(a: Id, c: Id) -> u64 {
    let own = w(a, |w| w.names.get(&(c as usize)).cloned());
    let shared = || NAMES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|n| n.0 == c as usize).map(|n| n.1.clone());
    let name = own.or_else(shared).unwrap_or_else(|| name_of(c));
    if let Some(n) = w(a, |w| w.classes.get(&name).copied()) {
        return n;
    }
    let mut line = vec![V::String(name.clone())];
    let mut up = send(c, "superclass", &[]);
    while !up.is_null() {
        line.push(V::String(name_of(up)));
        up = send(up, "superclass", &[]);
    }
    let more: Vec<V> = if responds(c, "classFallbacksForKeyedArchiver") { list(send(c, "classFallbacksForKeyedArchiver", &[])).into_iter().filter_map(string).map(V::String).collect() } else { Vec::new() };
    let mut d = BTreeMap::from([("$classname".to_owned(), V::String(name.clone())), ("$classes".to_owned(), V::Array(line))]);
    if !more.is_empty() {
        d.insert("$classhints".into(), V::Array(more));
    }
    w(a, |w| {
        let n = w.objects.len() as u64;
        w.objects.push(V::Dict(d));
        w.classes.insert(name, n);
        n
    })
}
/// Puts an object in the archive, if it is not there yet.
fn place(a: Id, given: Id) -> V {
    if given.is_null() {
        return V::Uid(0);
    }
    if let Some(n) = w(a, |w| w.places.get(&(given as usize)).copied()) {
        return V::Uid(n);
    }
    let delegate = w(a, |w| w.delegate) as Id;
    let mut o = given;
    if responds(delegate, "archiver:willEncodeObject:") {
        o = send(delegate, "archiver:willEncodeObject:", &[a as usize, o as usize]);
    }
    o = if o.is_null() { NIL } else { send(o, "replacementObjectForKeyedArchiver:", &[a as usize]) };
    if o != given && responds(delegate, "archiver:willReplaceObject:withObject:") {
        send(delegate, "archiver:willReplaceObject:withObject:", &[a as usize, given as usize, o as usize]);
    }
    if o.is_null() {
        w(a, |w| w.places.insert(given as usize, 0));
        return V::Uid(0);
    }
    let plain = if is_a(o, "NSString") && !is_a(o, "NSMutableString") {
        string(o).map(V::String)
    } else if is_a(o, "NSNumber") && !is_a(o, "NSDecimalNumber") {
        Some(number(o))
    } else if is_a(o, "NSData") && !is_a(o, "NSMutableData") {
        nsdata_to_vec(o).map(V::Data)
    } else {
        None
    };
    let is_plain = plain.is_some();
    let n = w(a, |w| {
        let n = w.objects.len() as u64;
        w.objects.push(plain.unwrap_or_else(|| V::Dict(BTreeMap::new())));
        w.places.insert(given as usize, n);
        w.places.insert(o as usize, n);
        w.kept.extend([Held::new(given), Held::new(o)]);
        n
    });
    if !is_plain {
        if !responds(o, "encodeWithCoder:") {
            raise("NSInvalidArgumentException", &format!("-[{} encodeWithCoder:]: unrecognized selector sent to instance {o:p}", name_of(object_getClass(o) as Id)));
            return V::Uid(0);
        }
        w(a, |w| w.open.push((n, 0)));
        send(o, "encodeWithCoder:", &[a as usize]);
        w(a, |w| w.open.pop());
        let c = place_class(a, send(o, "classForKeyedArchiver", &[]));
        w(a, |w| {
            if let V::Dict(d) = &mut w.objects[n as usize] {
                d.insert("$class".into(), V::Uid(c));
            }
        });
    }
    if responds(delegate, "archiver:didEncodeObject:") {
        send(delegate, "archiver:didEncodeObject:", &[a as usize, o as usize]);
    }
    V::Uid(n)
}

extern "C-unwind" fn e_object(a: Id, _: Sel, o: Id, key: Id) {
    let v = place(a, o);
    put(a, key_of(key), v);
}
/// An object that is only in the archive if something else puts it there: told at the end.
extern "C-unwind" fn e_maybe(a: Id, s: Sel, o: Id, key: Id) {
    let there = w(a, |w| w.places.contains_key(&(o as usize)));
    if there || o.is_null() {
        return e_object(a, s, o, key);
    }
    let at = w(a, |w| w.open.last().map(|o| o.0));
    let key = key_of(key);
    with::<Later, _>(crate::props::companion::<Later>(a, "conditional"), |l| l.0.push((at, key, o as usize)));
}
#[derive(Default)]
struct Later(Vec<(Option<u64>, String, usize)>);
extern "C-unwind" fn e_bool(a: Id, _: Sel, v: bool, key: Id) {
    put(a, key_of(key), V::Bool(v));
}
extern "C-unwind" fn e_int(a: Id, _: Sel, v: i32, key: Id) {
    put(a, key_of(key), V::Integer(v as i64));
}
extern "C-unwind" fn e_integer(a: Id, _: Sel, v: i64, key: Id) {
    put(a, key_of(key), V::Integer(v));
}
extern "C-unwind" fn e_float(a: Id, _: Sel, v: f32, key: Id) {
    put(a, key_of(key), V::Real(v as f64));
}
extern "C-unwind" fn e_double(a: Id, _: Sel, v: f64, key: Id) {
    put(a, key_of(key), V::Real(v));
}
extern "C-unwind" fn e_bytes(a: Id, _: Sel, b: *const u8, n: usize, key: Id) {
    // SAFETY: the caller's bytes.
    put(a, key_of(key), V::Data(if n == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(b, n) }.to_vec() }));
}
use obuntu_abi_darwin::guest_call::GuestRect;
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Size(f64, f64);
extern "C-unwind" fn e_pair(a: Id, _: Sel, p: Size, key: Id) {
    let v = place(a, text(&format!("{{{}, {}}}", p.0, p.1)));
    put(a, key_of(key), v);
}
extern "C-unwind" fn e_rect(a: Id, _: Sel, r: GuestRect, key: Id) {
    let v = place(a, text(&format!("{{{{{}, {}}}, {{{}, {}}}}}", r.x, r.y, r.w, r.h)));
    put(a, key_of(key), v);
}
extern "C-unwind" fn e_next(a: Id, _: Sel, o: Id) {
    let k = next_key(a);
    let v = place(a, o);
    put(a, k, v);
}
fn plain_value(a: Id, kind: &[u8], at: *const u8) -> V {
    // SAFETY: the caller's value, of the type it says.
    unsafe {
        match kind.first() {
            Some(b'@' | b'#') => place(a, *at.cast::<Id>()),
            Some(b'c') => V::Integer(*at.cast::<i8>() as i64),
            Some(b'C') => V::Integer(*at as i64),
            Some(b'B') => V::Bool(*at != 0),
            Some(b's') => V::Integer(at.cast::<i16>().read_unaligned() as i64),
            Some(b'S') => V::Integer(at.cast::<u16>().read_unaligned() as i64),
            Some(b'i' | b'l') => V::Integer(at.cast::<i32>().read_unaligned() as i64),
            Some(b'I' | b'L') => V::Integer(at.cast::<u32>().read_unaligned() as i64),
            Some(b'q' | b'Q') => V::Integer(at.cast::<i64>().read_unaligned()),
            Some(b'f') => V::Real(at.cast::<f32>().read_unaligned() as f64),
            Some(b'd') => V::Real(at.cast::<f64>().read_unaligned()),
            Some(b'*' | b':') => {
                let s = *at.cast::<*const c_char>();
                if s.is_null() { V::Uid(0) } else { place(a, text(&CStr::from_ptr(s).to_string_lossy())) }
            }
            _ => V::Data(std::slice::from_raw_parts(at, crate::invocation::size_of_type(kind)).to_vec()),
        }
    }
}
extern "C-unwind" fn e_value(a: Id, _: Sel, kind: *const c_char, at: *const u8) {
    let k = next_key(a);
    // SAFETY: a type is a string.
    let v = plain_value(a, unsafe { CStr::from_ptr(kind) }.to_bytes(), at);
    put(a, k, v);
}
extern "C-unwind" fn e_next_bytes(a: Id, _: Sel, b: *const u8, n: usize) {
    let k = next_key(a);
    // SAFETY: the caller's bytes.
    put(a, k, V::Data(if n == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(b, n) }.to_vec() }));
}
extern "C-unwind" fn finish(a: Id, _: Sel) {
    if w(a, |w| w.done) {
        return;
    }
    let delegate = w(a, |w| w.delegate) as Id;
    if responds(delegate, "archiverWillFinish:") {
        send(delegate, "archiverWillFinish:", &[a as usize]);
    }
    if crate::props::load(a, "conditional") != 0 {
        let later = with::<Later, _>(crate::props::companion::<Later>(a, "conditional"), |l| std::mem::take(&mut l.0));
        w(a, |w| {
            for (at, key, o) in later {
                let v = V::Uid(w.places.get(&o).copied().unwrap_or(0));
                match at.map(|n| &mut w.objects[n as usize]) {
                    Some(V::Dict(d)) => drop(d.insert(key, v)),
                    _ => drop(w.top.insert(key, v)),
                }
            }
        });
    }
    let into = w(a, |w| {
        w.done = true;
        w.kept.clear();
        w.into.get()
    });
    if !into.is_null() {
        send(into, "setData:", &[objc_autorelease(nsdata_from_bytes(&bytes_of(a))) as usize]);
    }
    if responds(delegate, "archiverDidFinish:") {
        send(delegate, "archiverDidFinish:", &[a as usize]);
    }
}
fn bytes_of(a: Id) -> Vec<u8> {
    let (v, format) = w(a, |w| {
        let d = [
            ("$archiver", V::String("NSKeyedArchiver".into())),
            ("$version", V::Integer(100_000)),
            ("$top", V::Dict(w.top.clone())),
            ("$objects", V::Array(w.objects.clone())),
        ];
        (V::Dict(d.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()), w.format)
    });
    if format == XML { obuntu_macho::plist::write_xml(&v).into_bytes() } else { obuntu_macho::plist::write_binary(&v) }
}
extern "C-unwind" fn encoded(a: Id, s: Sel) -> Id {
    finish(a, s);
    objc_autorelease(nsdata_from_bytes(&bytes_of(a)))
}
extern "C-unwind" fn init_writer(a: Id, _: Sel, secure: bool) -> Id {
    w(a, |w| w.secure = secure);
    a
}
extern "C-unwind" fn init_writer_plain(a: Id, _: Sel) -> Id {
    w(a, |_| ());
    a
}
extern "C-unwind" fn init_writer_into(a: Id, _: Sel, data: Id) -> Id {
    w(a, |w| w.into = Held::new(data));
    a
}
fn archived(root: Id, secure: bool) -> Id {
    let a = objc_autorelease(send(send(class("NSKeyedArchiver"), "alloc", &[]), "initRequiringSecureCoding:", &[secure as usize]));
    pooled(|| {
        send(a, "encodeObject:forKey:", &[root as usize, text("root") as usize]);
    });
    send(a, "encodedData", &[])
}
extern "C-unwind" fn with_root(_: Id, _: Sel, root: Id, secure: bool, _error: *mut Id) -> Id {
    archived(root, secure)
}
extern "C-unwind" fn with_root_old(_: Id, _: Sel, root: Id) -> Id {
    archived(root, false)
}
extern "C-unwind" fn root_to_file(_: Id, _: Sel, root: Id, path: Id) -> bool {
    asks(archived(root, false), "writeToFile:atomically:", &[path as usize, 1])
}
extern "C-unwind" fn w_format(a: Id, _: Sel) -> usize {
    w(a, |w| w.format)
}
extern "C-unwind" fn w_set_format(a: Id, _: Sel, f: usize) {
    w(a, |w| w.format = f);
}
extern "C-unwind" fn w_secure(a: Id, _: Sel) -> bool {
    w(a, |w| w.secure)
}
extern "C-unwind" fn w_set_secure(a: Id, _: Sel, v: bool) {
    w(a, |w| w.secure = v);
}
extern "C-unwind" fn w_delegate(a: Id, _: Sel) -> Id {
    w(a, |w| w.delegate) as Id
}
extern "C-unwind" fn w_set_delegate(a: Id, _: Sel, d: Id) {
    w(a, |w| w.delegate = d as usize);
}
extern "C-unwind" fn w_set_name(a: Id, _: Sel, name: Id, c: Id) {
    let n = string(name);
    w(a, |w| match n {
        Some(n) => drop(w.names.insert(c as usize, n)),
        None => drop(w.names.remove(&(c as usize))),
    });
}
extern "C-unwind" fn w_name(a: Id, _: Sel, c: Id) -> Id {
    w(a, |w| w.names.get(&(c as usize)).cloned()).map_or(NIL, |n| text(&n))
}
extern "C-unwind" fn set_shared_name(_: Id, _: Sel, name: Id, c: Id) {
    let mut all = NAMES.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|n| n.0 != c as usize);
    if let Some(n) = string(name) {
        all.push((c as usize, n));
    }
}

// ---------------------------------------------------------------- Reading

#[derive(Default)]
struct Reader {
    objects: Vec<V>,
    top: BTreeMap<String, V>,
    made: HashMap<u64, Held>,
    open: Vec<(u64, u64)>,
    unnamed: u64,
    delegate: usize,
    classes: HashMap<String, usize>,
    kept: Vec<Held>,
    secure: bool,
    /// Whether what goes wrong is told by `error` rather than thrown.
    tells: bool,
    error: Held,
}
static CLASSES: std::sync::Mutex<Vec<(String, usize)>> = std::sync::Mutex::new(Vec::new());
fn r<R>(o: Id, f: impl FnOnce(&mut Reader) -> R) -> R {
    with::<Reader, _>(o, f)
}
fn load(u: Id, b: &[u8]) -> Result<(), String> {
    let Ok(V::Dict(mut d)) = obuntu_macho::plist::parse_plist(b) else { return Err("the data isn’t a keyed archive".into()) };
    let (Some(V::Array(objects)), Some(V::Dict(top))) = (d.remove("$objects"), d.remove("$top")) else { return Err("the data isn’t a keyed archive".into()) };
    r(u, |r| (r.objects, r.top) = (objects, top));
    Ok(())
}
fn wrong(message: &str) -> Id {
    const CORRUPT: isize = 4864;
    objc_autorelease(crate::extras::nserror_new("NSCocoaErrorDomain", CORRUPT, message))
}
extern "C-unwind" fn fail(u: Id, _: Sel, error: Id) {
    let tells = r(u, |r| {
        if r.error.get().is_null() {
            r.error = Held::new(error);
        }
        r.tells
    });
    if !tells {
        let why = string(send(error, "localizedDescription", &[])).unwrap_or_default();
        raise("NSInvalidUnarchiveOperationException", &why);
    }
}
fn failed(u: Id, message: &str) {
    send(u, "failWithError:", &[wrong(message) as usize]);
}
fn value(u: Id, key: &str) -> Option<V> {
    r(u, |r| match r.open.last() {
        Some(&(n, _)) => match &r.objects[n as usize] {
            V::Dict(d) => d.get(key).cloned(),
            _ => None,
        },
        None => r.top.get(key).cloned(),
    })
}
/// The class an archived object is of, by the names written with it.
fn class_for(u: Id, at: u64) -> Id {
    let (name, line) = r(u, |r| match r.objects.get(at as usize) {
        Some(V::Dict(d)) => {
            let words = |k: &str| match d.get(k) {
                Some(V::Array(a)) => a.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
                _ => Vec::new(),
            };
            let mut line: Vec<String> = words("$classhints");
            line.extend(words("$classes"));
            (d.get("$classname").and_then(|v| v.as_str()).unwrap_or_default().to_owned(), line)
        }
        _ => (String::new(), Vec::new()),
    });
    let own = r(u, |r| r.classes.get(&name).copied());
    let shared = || CLASSES.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|c| c.0 == name).map(|c| c.1);
    if let Some(c) = own.or_else(shared) {
        return c as Id;
    }
    let c = class_named(&name);
    if !c.is_null() {
        return send(c, "classForKeyedUnarchiver", &[]);
    }
    let delegate = r(u, |r| r.delegate) as Id;
    if responds(delegate, "unarchiver:cannotDecodeObjectOfClassName:originalClasses:") {
        let names = array(line.iter().map(|n| text(n)).collect());
        let c = send(delegate, "unarchiver:cannotDecodeObjectOfClassName:originalClasses:", &[u as usize, text(&name) as usize, names as usize]);
        if !c.is_null() {
            return c;
        }
    }
    // One it was made from that is known here, but not the root of everything.
    if let Some(c) = line.iter().filter(|n| *n != "NSObject").map(|n| class_named(n)).find(|c| !c.is_null()) {
        return c;
    }
    failed(u, &format!("*** -[NSKeyedUnarchiver decodeObjectForKey:]: cannot decode object of class ({name}) for key (root) because no class named \"{name}\" was found; the class needs to be defined in source code or linked in from a library (ensure the class is part of the correct target). If the class was renamed, use setClassName:forClass: to add a class translation mapping to NSKeyedUnarchiver"));
    NIL
}
fn object(u: Id, v: &V) -> Id {
    let n = match v {
        V::Uid(0) => return NIL,
        V::Uid(n) => *n,
        // A value where an object was asked for.
        other => return plain(other),
    };
    if let Some(o) = r(u, |r| r.made.get(&n).map(Held::get)) {
        return o;
    }
    let Some(v) = r(u, |r| r.objects.get(n as usize).cloned()) else {
        failed(u, "the archive is damaged");
        return NIL;
    };
    let class_at = match &v {
        V::String(s) if s == NULL => return NIL,
        V::Dict(d) => match d.get("$class") {
            Some(V::Uid(c)) => *c,
            _ => return NIL,
        },
        other => {
            let o = plain(other);
            r(u, |r| r.made.insert(n, Held::new(o)));
            return o;
        }
    };
    let c = class_for(u, class_at);
    if c.is_null() {
        return NIL;
    }
    let new = send(c, "allocWithZone:", &[0]);
    // It may be part of itself.
    r(u, |r| {
        r.made.insert(n, Held::new(new));
        r.open.push((n, 0));
    });
    let mut o = if responds(new, "initWithCoder:") {
        send(new, "initWithCoder:", &[u as usize])
    } else {
        failed(u, &format!("-[{} initWithCoder:]: unrecognized selector sent to instance {new:p}", name_of(c)));
        NIL
    };
    r(u, |r| r.open.pop());
    if !o.is_null() {
        o = send(o, "awakeAfterUsingCoder:", &[u as usize]);
    }
    let delegate = r(u, |r| r.delegate) as Id;
    if !o.is_null() && responds(delegate, "unarchiver:didDecodeObject:") {
        let other = send(delegate, "unarchiver:didDecodeObject:", &[u as usize, o as usize]);
        if other != o && responds(delegate, "unarchiver:willReplaceObject:withObject:") {
            send(delegate, "unarchiver:willReplaceObject:withObject:", &[u as usize, o as usize, other as usize]);
        }
        o = other;
    }
    // What it had before, if it is another now, goes when the archive does.
    let old = r(u, |r| r.made.insert(n, Held::new(o)));
    r(u, |r| r.kept.extend(old));
    if !o.is_null() {
        objc_autorelease(o);
    }
    o
}
fn plain(v: &V) -> Id {
    objc_autorelease(crate::collections::plist_value_to_objc(v))
}

extern "C-unwind" fn d_contains(u: Id, _: Sel, key: Id) -> bool {
    value(u, &key_of(key)).is_some()
}
extern "C-unwind" fn d_object(u: Id, _: Sel, key: Id) -> Id {
    value(u, &key_of(key)).map_or(NIL, |v| object(u, &v))
}
/// Whether an object is one of those a caller will take; said if not.
fn of_classes(u: Id, o: Id, classes: Vec<Id>, key: Id) -> Id {
    if o.is_null() || classes.is_empty() || !r(u, |r| r.secure) || classes.iter().any(|&c| asks(o, "isKindOfClass:", &[c as usize])) {
        return o;
    }
    let names: Vec<String> = classes.iter().map(|&c| name_of(c)).collect();
    failed(u, &format!("value for key '{}' was of unexpected class '{}'. Allowed classes are: {names:?}", string(key).unwrap_or_default(), name_of(object_getClass(o) as Id)));
    NIL
}
extern "C-unwind" fn d_object_of(u: Id, s: Sel, c: Id, key: Id) -> Id {
    of_classes(u, d_object(u, s, key), vec![c], key)
}
extern "C-unwind" fn d_object_of_many(u: Id, s: Sel, classes: Id, key: Id) -> Id {
    of_classes(u, d_object(u, s, key), list(send(classes, "allObjects", &[])), key)
}
extern "C-unwind" fn d_array_of(u: Id, s: Sel, c: Id, key: Id) -> Id {
    let a = of_classes(u, d_object(u, s, key), vec![class("NSArray")], key);
    if list(a).into_iter().all(|i| of_classes(u, i, vec![c], key) == i) { a } else { NIL }
}
extern "C-unwind" fn d_array_of_many(u: Id, s: Sel, classes: Id, key: Id) -> Id {
    let a = of_classes(u, d_object(u, s, key), vec![class("NSArray")], key);
    let classes = list(send(classes, "allObjects", &[]));
    if list(a).into_iter().all(|i| of_classes(u, i, classes.clone(), key) == i) { a } else { NIL }
}
fn whole(v: Option<V>) -> i64 {
    match v {
        Some(V::Integer(n)) => n,
        Some(V::Bool(b)) => b as i64,
        Some(V::Real(r)) => r as i64,
        _ => 0,
    }
}
fn real(v: Option<V>) -> f64 {
    match v {
        Some(V::Real(r)) => r,
        Some(V::Integer(n)) => n as f64,
        Some(V::Bool(b)) => b as i64 as f64,
        _ => 0.0,
    }
}
/// A value that may have been put there as an object.
fn scalar(u: Id, key: Id) -> Option<V> {
    match value(u, &key_of(key)) {
        Some(V::Uid(n)) => r(u, |r| r.objects.get(n as usize).cloned()),
        v => v,
    }
}
extern "C-unwind" fn d_bool(u: Id, _: Sel, key: Id) -> bool {
    whole(scalar(u, key)) != 0
}
extern "C-unwind" fn d_int(u: Id, _: Sel, key: Id) -> i32 {
    whole(scalar(u, key)).clamp(i32::MIN as i64, u32::MAX as i64) as i32
}
extern "C-unwind" fn d_integer(u: Id, _: Sel, key: Id) -> i64 {
    whole(scalar(u, key))
}
extern "C-unwind" fn d_float(u: Id, _: Sel, key: Id) -> f32 {
    real(scalar(u, key)) as f32
}
extern "C-unwind" fn d_double(u: Id, _: Sel, key: Id) -> f64 {
    real(scalar(u, key))
}
/// Bytes that stay as long as the archive's reader.
fn lent(u: Id, b: &[u8], n: *mut usize) -> *const u8 {
    let d = Held::new(objc_autorelease(nsdata_from_bytes(b)));
    if !n.is_null() {
        // SAFETY: a place of the caller's.
        unsafe { *n = b.len() };
    }
    let at = send(d.get(), "bytes", &[]) as *const u8;
    r(u, |r| r.kept.push(d));
    at
}
extern "C-unwind" fn d_bytes(u: Id, _: Sel, key: Id, n: *mut usize) -> *const u8 {
    match scalar(u, key) {
        Some(V::Data(b)) => lent(u, &b, n),
        _ => lent(u, &[], n),
    }
}
fn numbers(u: Id, key: Id) -> Vec<f64> {
    let Some(V::String(s)) = scalar(u, key) else { return Vec::new() };
    s.split(|c: char| matches!(c, '{' | '}' | ',') || c.is_whitespace()).filter_map(|p| p.parse().ok()).collect()
}
extern "C-unwind" fn d_pair(u: Id, _: Sel, key: Id) -> Size {
    match numbers(u, key)[..] {
        [a, b, ..] => Size(a, b),
        _ => Size::default(),
    }
}
extern "C-unwind" fn d_rect(u: Id, _: Sel, key: Id) -> GuestRect {
    match numbers(u, key)[..] {
        [x, y, w, h, ..] => GuestRect { x, y, w, h },
        _ => GuestRect::default(),
    }
}
fn next_value(u: Id) -> Option<V> {
    let k = r(u, |r| {
        let n = match r.open.last_mut() {
            Some(o) => &mut o.1,
            None => &mut r.unnamed,
        };
        *n += 1;
        format!("${}", *n - 1)
    });
    value(u, &k)
}
extern "C-unwind" fn d_next(u: Id, _: Sel) -> Id {
    next_value(u).map_or(NIL, |v| object(u, &v))
}
extern "C-unwind" fn d_next_bytes(u: Id, _: Sel, n: *mut usize) -> *const u8 {
    match next_value(u) {
        Some(V::Data(b)) => lent(u, &b, n),
        _ => lent(u, &[], n),
    }
}
extern "C-unwind" fn d_value(u: Id, _: Sel, kind: *const c_char, to: *mut u8) {
    // SAFETY: a type is a string, and there is room for a value of it.
    unsafe {
        let kind = CStr::from_ptr(kind).to_bytes();
        let v = next_value(u);
        match kind.first() {
            Some(b'@' | b'#') => *to.cast::<Id>() = v.map_or(NIL, |v| objc_retain(object(u, &v))),
            Some(b'f') => to.cast::<f32>().write_unaligned(real(v) as f32),
            Some(b'd') => to.cast::<f64>().write_unaligned(real(v)),
            Some(b'*' | b':') => {
                let s = v.map_or(NIL, |v| object(u, &v));
                *to.cast::<*const c_char>() = if s.is_null() { std::ptr::null() } else { send(s, "UTF8String", &[]) as *const c_char };
            }
            _ => {
                let n = crate::invocation::size_of_type(kind);
                match v {
                    Some(V::Data(b)) => std::ptr::copy_nonoverlapping(b.as_ptr(), to, b.len().min(n)),
                    v => std::ptr::copy_nonoverlapping(whole(v).to_le_bytes().as_ptr(), to, n.min(8)),
                }
            }
        }
    }
}
fn begin(u: Id, data: Id, error: *mut Id) -> Id {
    if let Err(e) = load(u, &nsdata_to_vec(data).unwrap_or_default()) {
        if !error.is_null() {
            // SAFETY: a place of the caller's.
            unsafe { *error = wrong(&e) };
        }
        return NIL;
    }
    u
}
extern "C-unwind" fn init_reader(u: Id, _: Sel, data: Id, error: *mut Id) -> Id {
    r(u, |r| (r.secure, r.tells) = (true, true));
    begin(u, data, error)
}
extern "C-unwind" fn init_reader_old(u: Id, _: Sel, data: Id) -> Id {
    let made = begin(u, data, std::ptr::null_mut());
    if made.is_null() {
        raise("NSInvalidArgumentException", "*** -[NSKeyedUnarchiver initForReadingWithData:]: incomprehensible archive");
    }
    made
}
extern "C-unwind" fn finish_reading(u: Id, _: Sel) {
    let delegate = r(u, |r| r.delegate) as Id;
    if responds(delegate, "unarchiverWillFinish:") {
        send(delegate, "unarchiverWillFinish:", &[u as usize]);
    }
    let (made, kept) = r(u, |r| (std::mem::take(&mut r.made), std::mem::take(&mut r.kept)));
    drop((made, kept));
    if responds(delegate, "unarchiverDidFinish:") {
        send(delegate, "unarchiverDidFinish:", &[u as usize]);
    }
}
/// The root of an archive, of one of some classes.
fn root(data: Id, classes: Vec<Id>, secure: bool, error: *mut Id) -> Id {
    let u = objc_autorelease(send(send(class("NSKeyedUnarchiver"), "alloc", &[]), "initForReadingFromData:error:", &[data as usize, error as usize]));
    if u.is_null() {
        return NIL;
    }
    r(u, |r| r.secure = secure);
    let key = text("root");
    let o = of_classes(u, d_object(u, std::ptr::null(), key), classes, key);
    let bad = r(u, |r| r.error.clone());
    if !bad.get().is_null() {
        if !error.is_null() {
            // SAFETY: a place of the caller's.
            unsafe { *error = objc_autorelease(objc_retain(bad.get())) };
        }
        return NIL;
    }
    if o.is_null() {
        return NIL;
    }
    objc_autorelease(objc_retain(o))
}
extern "C-unwind" fn root_of(_: Id, _: Sel, c: Id, data: Id, error: *mut Id) -> Id {
    root(data, vec![c], true, error)
}
extern "C-unwind" fn root_of_many(_: Id, _: Sel, classes: Id, data: Id, error: *mut Id) -> Id {
    root(data, list(send(classes, "allObjects", &[])), true, error)
}
extern "C-unwind" fn root_array(_: Id, _: Sel, c: Id, data: Id, error: *mut Id) -> Id {
    let a = root(data, vec![class("NSArray")], true, error);
    if list(a).into_iter().all(|i| asks(i, "isKindOfClass:", &[c as usize])) { a } else { NIL }
}
extern "C-unwind" fn root_dictionary(_: Id, _: Sel, _keys: Id, _objects: Id, data: Id, error: *mut Id) -> Id {
    root(data, vec![class("NSDictionary")], true, error)
}
extern "C-unwind" fn root_old(_: Id, _: Sel, data: Id) -> Id {
    if data.is_null() { NIL } else { root(data, Vec::new(), false, std::ptr::null_mut()) }
}
extern "C-unwind" fn root_top(_: Id, _: Sel, data: Id, error: *mut Id) -> Id {
    root(data, Vec::new(), false, error)
}
extern "C-unwind" fn root_file(c: Id, s: Sel, path: Id) -> Id {
    let d = send(class("NSData"), "dataWithContentsOfFile:", &[path as usize]);
    root_old(c, s, d)
}
extern "C-unwind" fn d_top_object(u: Id, s: Sel, key: Id, error: *mut Id) -> Id {
    d_top_object_of(u, s, NIL, key, error)
}
extern "C-unwind" fn d_top_object_of(u: Id, s: Sel, c: Id, key: Id, error: *mut Id) -> Id {
    let before = r(u, |r| std::mem::replace(&mut r.tells, true));
    let o = of_classes(u, d_object(u, s, key), if c.is_null() { Vec::new() } else { vec![c] }, key);
    let bad = r(u, |r| {
        r.tells = before;
        r.error.clone()
    });
    if !bad.get().is_null() && !error.is_null() {
        // SAFETY: a place of the caller's.
        unsafe { *error = objc_autorelease(objc_retain(bad.get())) };
    }
    o
}
extern "C-unwind" fn r_error(u: Id, _: Sel) -> Id {
    r(u, |r| r.error.get())
}
extern "C-unwind" fn r_secure(u: Id, _: Sel) -> bool {
    r(u, |r| r.secure)
}
extern "C-unwind" fn r_set_secure(u: Id, _: Sel, v: bool) {
    r(u, |r| r.secure = v);
}
extern "C-unwind" fn r_policy(u: Id, _: Sel) -> isize {
    r(u, |r| r.tells) as isize
}
extern "C-unwind" fn r_set_policy(u: Id, _: Sel, v: isize) {
    r(u, |r| r.tells = v != 0);
}
extern "C-unwind" fn r_delegate(u: Id, _: Sel) -> Id {
    r(u, |r| r.delegate) as Id
}
extern "C-unwind" fn r_set_delegate(u: Id, _: Sel, d: Id) {
    r(u, |r| r.delegate = d as usize);
}
extern "C-unwind" fn r_set_class(u: Id, _: Sel, c: Id, name: Id) {
    let n = string(name).unwrap_or_default();
    r(u, |r| {
        r.classes.remove(&n);
        if !c.is_null() {
            r.classes.insert(n, c as usize);
        }
    });
}
extern "C-unwind" fn r_class(u: Id, _: Sel, name: Id) -> Id {
    r(u, |r| r.classes.get(&string(name).unwrap_or_default()).copied()).unwrap_or(0) as Id
}
extern "C-unwind" fn set_shared_class(_: Id, _: Sel, c: Id, name: Id) {
    let n = string(name).unwrap_or_default();
    let mut all = CLASSES.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|c| c.0 != n);
    if !c.is_null() {
        all.push((n, c as usize));
    }
}

// ---------------------------------------------------------------- Any coder, any object

extern "C-unwind" fn yes(_: Id, _: Sel) -> bool {
    true
}
extern "C-unwind" fn no(_: Id, _: Sel) -> bool {
    false
}
extern "C-unwind" fn itself(o: Id, _: Sel) -> Id {
    o
}
extern "C-unwind" fn itself_for(o: Id, _: Sel, _coder: Id) -> Id {
    o
}
extern "C-unwind" fn own_class(o: Id, _: Sel) -> Id {
    send(o, "classForCoder", &[])
}
extern "C-unwind" fn system(_: Id, _: Sel) -> u32 {
    // What macOS 10.x and later say; formats have not changed since.
    2000
}
extern "C-unwind" fn version_of(_: Id, _: Sel, _name: Id) -> isize {
    0
}
/// Methods a coder of an app's own has to have: this is what happens to one without.
macro_rules! must_have {
    ($($sel:literal)*) => {&[$(($sel, {
        extern "C-unwind" fn f(c: Id, _: Sel) -> usize {
            raise("NSInvalidArgumentException", &format!("*** -{} cannot be sent to an abstract object of class {}: Create a concrete instance!", $sel, name_of(object_getClass(c) as Id)));
            0
        }
        f as P
    })),*]};
}

// ---------------------------------------------------------------- What values write

fn encode(o: Id, c: Id, key: &str) {
    send(c, "encodeObject:forKey:", &[o as usize, text(key) as usize]);
}
fn decode(c: Id, key: &str) -> Id {
    send(c, "decodeObjectForKey:", &[text(key) as usize])
}
fn encode_int(c: Id, v: i64, key: &str) {
    send(c, "encodeInteger:forKey:", &[v as usize, text(key) as usize]);
}
fn decode_int(c: Id, key: &str) -> i64 {
    send(c, "decodeIntegerForKey:", &[text(key) as usize]) as i64
}
fn encode_real(c: Id, v: f64, key: &str) {
    type F = extern "C-unwind" fn(Id, Sel, f64, Id);
    let s = obuntu_abi_objc::selector::intern_sel("encodeDouble:forKey:");
    let f = obuntu_abi_objc::runtime::class_getMethodImplementation(object_getClass(c), s);
    if !f.is_null() {
        // SAFETY: the method, as `NSCoder` declares it.
        let f = unsafe { std::mem::transmute::<P, F>(f) };
        f(c, s, v, text(key));
    }
}
fn decode_real(c: Id, key: &str) -> f64 {
    let s = obuntu_abi_objc::selector::intern_sel("decodeDoubleForKey:");
    let f = obuntu_abi_objc::runtime::class_getMethodImplementation(object_getClass(c), s);
    if f.is_null() {
        return 0.0;
    }
    let b = crate::invocation::call_typed(c, s, f, b"d@:@", &[(text(key) as u64).to_le_bytes().to_vec()]);
    f64::from_le_bytes(b.try_into().unwrap_or_default())
}
fn has(c: Id, key: &str) -> bool {
    asks(c, "containsValueForKey:", &[text(key) as usize])
}
/// Lists go under one key. The archive of a coder of an app's own takes them one by one.
fn encode_list(c: Id, all: &[Id], key: &str) {
    if is_a(c, "NSKeyedArchiver") {
        let v = all.iter().map(|&o| place(c, o)).collect();
        return put(c, key.into(), V::Array(v));
    }
    for (i, &o) in all.iter().enumerate() {
        encode(o, c, &format!("{}.{i}", key.trim_end_matches('s')));
    }
}
fn decode_list(c: Id, key: &str) -> Vec<Id> {
    if is_a(c, "NSKeyedUnarchiver") {
        if let Some(V::Array(all)) = value(c, key) {
            return all.iter().map(|v| object(c, v)).collect();
        }
    }
    let one = key.trim_end_matches('s');
    (0..).map(|i| format!("{one}.{i}")).take_while(|k| has(c, k)).map(|k| decode(c, &k)).collect()
}
fn full(all: Vec<Id>) -> Vec<Id> {
    all.into_iter().filter(|o| !o.is_null()).collect()
}
extern "C-unwind" fn array_out(o: Id, _: Sel, c: Id) {
    encode_list(c, &list(o), "NS.objects");
}
extern "C-unwind" fn array_in(o: Id, _: Sel, c: Id) -> Id {
    send(o, "initWithArray:", &[array(full(decode_list(c, "NS.objects"))) as usize])
}
extern "C-unwind" fn set_out(o: Id, _: Sel, c: Id) {
    encode_list(c, &list(send(o, "allObjects", &[])), "NS.objects");
}
extern "C-unwind" fn ordered_out(o: Id, _: Sel, c: Id) {
    for (i, &v) in list(send(o, "array", &[])).iter().enumerate() {
        encode(v, c, &format!("NS.object.{i}"));
    }
}
extern "C-unwind" fn dictionary_out(o: Id, _: Sel, c: Id) {
    let keys = list(send(o, "allKeys", &[]));
    let values: Vec<Id> = keys.iter().map(|&k| send(o, "objectForKey:", &[k as usize])).collect();
    encode_list(c, &keys, "NS.keys");
    encode_list(c, &values, "NS.objects");
}
extern "C-unwind" fn dictionary_in(o: Id, _: Sel, c: Id) -> Id {
    let (k, v) = (decode_list(c, "NS.keys"), decode_list(c, "NS.objects"));
    let (k, v): (Vec<Id>, Vec<Id>) = k.into_iter().zip(v).filter(|p| !p.0.is_null() && !p.1.is_null()).unzip();
    send(o, "initWithObjects:forKeys:", &[array(v) as usize, array(k) as usize])
}
extern "C-unwind" fn string_out(o: Id, _: Sel, c: Id) {
    encode(text(&string(o).unwrap_or_default()), c, "NS.string");
}
extern "C-unwind" fn string_in(o: Id, _: Sel, c: Id) -> Id {
    let s = if has(c, "NS.string") { decode(c, "NS.string") } else { send(c, "decodeObject", &[]) };
    send(o, "initWithString:", &[if s.is_null() { text("") } else { s } as usize])
}
extern "C-unwind" fn data_out(o: Id, _: Sel, c: Id) {
    encode(objc_autorelease(nsdata_from_bytes(&nsdata_to_vec(o).unwrap_or_default())), c, "NS.data");
}
extern "C-unwind" fn data_in(o: Id, _: Sel, c: Id) -> Id {
    let mut b = nsdata_to_vec(decode(c, "NS.data")).unwrap_or_default();
    if b.is_empty() && has(c, "NS.bytes") {
        let mut n = 0usize;
        let at = send(c, "decodeBytesForKey:returnedLength:", &[text("NS.bytes") as usize, &raw mut n as usize]) as *const u8;
        // SAFETY: bytes the coder keeps, as many as it says.
        b = if n == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(at, n) }.to_vec() };
    }
    send(o, "initWithBytes:length:", &[b.as_ptr() as usize, b.len()])
}
extern "C-unwind" fn date_out(o: Id, _: Sel, c: Id) {
    encode_real(c, asks_real(o, "timeIntervalSinceReferenceDate"), "NS.time");
}
extern "C-unwind" fn date_in(_: Id, _: Sel, c: Id) -> Id {
    crate::url_date::nsdate_from_reference(decode_real(c, "NS.time"))
}
extern "C-unwind" fn url_out(o: Id, _: Sel, c: Id) {
    encode(send(o, "baseURL", &[]), c, "NS.base");
    encode(send(o, "relativeString", &[]), c, "NS.relative");
}
extern "C-unwind" fn url_in(o: Id, _: Sel, c: Id) -> Id {
    let (base, rest) = (decode(c, "NS.base"), decode(c, "NS.relative"));
    if rest.is_null() { NIL } else { send(o, "initWithString:relativeToURL:", &[rest as usize, base as usize]) }
}
extern "C-unwind" fn null_out(_: Id, _: Sel, _: Id) {}
extern "C-unwind" fn null_in(_: Id, _: Sel, _: Id) -> Id {
    send(class("NSNull"), "null", &[])
}
extern "C-unwind" fn uuid_out(o: Id, _: Sel, c: Id) {
    let mut b = [0u8; 16];
    send(o, "getUUIDBytes:", &[b.as_mut_ptr() as usize]);
    send(c, "encodeBytes:length:forKey:", &[b.as_ptr() as usize, 16, text("NS.uuidbytes") as usize]);
}
extern "C-unwind" fn uuid_in(o: Id, _: Sel, c: Id) -> Id {
    let mut n = 0usize;
    let at = send(c, "decodeBytesForKey:returnedLength:", &[text("NS.uuidbytes") as usize, &raw mut n as usize]);
    if n == 16 { send(o, "initWithUUIDBytes:", &[at as usize]) } else { NIL }
}
extern "C-unwind" fn error_out(o: Id, _: Sel, c: Id) {
    encode(send(o, "domain", &[]), c, "NSDomain");
    encode_int(c, send(o, "code", &[]) as i64, "NSCode");
    encode(send(o, "userInfo", &[]), c, "NSUserInfo");
}
extern "C-unwind" fn error_in(o: Id, _: Sel, c: Id) -> Id {
    send(o, "initWithDomain:code:userInfo:", &[decode(c, "NSDomain") as usize, decode_int(c, "NSCode") as usize, decode(c, "NSUserInfo") as usize])
}
fn runs(o: Id) -> Vec<(usize, usize)> {
    let mut all: Vec<(usize, usize)> = Vec::new();
    let mut i = send(o, "firstIndex", &[]) as usize;
    while i != NOT_FOUND {
        match all.last_mut() {
            Some(r) if r.0 + r.1 == i => r.1 += 1,
            _ => all.push((i, 1)),
        }
        i = send(o, "indexGreaterThanIndex:", &[i]) as usize;
    }
    all
}
extern "C-unwind" fn indexes_out(o: Id, _: Sel, c: Id) {
    let all = runs(o);
    encode_int(c, all.len() as i64, "NSRangeCount");
    if let [(at, n)] = all[..] {
        encode_int(c, at as i64, "NSLocation");
        encode_int(c, n as i64, "NSLength");
    } else if !all.is_empty() {
        // Each number in groups of seven bits, the lowest first.
        let mut b = Vec::new();
        for mut v in all.into_iter().flat_map(|r| [r.0, r.1]) {
            while v >= 0x80 {
                b.push(v as u8 | 0x80);
                v >>= 7;
            }
            b.push(v as u8);
        }
        encode(objc_autorelease(nsdata_from_bytes(&b)), c, "NSRangeData");
    }
}
extern "C-unwind" fn indexes_in(o: Id, _: Sel, c: Id) -> Id {
    let all = send(class("NSMutableIndexSet"), "indexSet", &[]);
    if decode_int(c, "NSRangeCount") == 1 {
        send(all, "addIndexesInRange:", &[decode_int(c, "NSLocation") as usize, decode_int(c, "NSLength") as usize]);
    } else {
        let (mut numbers, mut v, mut shift) = (Vec::new(), 0usize, 0);
        for b in nsdata_to_vec(decode(c, "NSRangeData")).unwrap_or_default() {
            v |= ((b & 0x7f) as usize) << shift;
            shift += 7;
            if b < 0x80 {
                numbers.push(std::mem::take(&mut v));
                shift = 0;
            }
        }
        for r in numbers.chunks_exact(2) {
            send(all, "addIndexesInRange:", &[r[0], r[1]]);
        }
    }
    send(o, "initWithIndexSet:", &[all as usize])
}
extern "C-unwind" fn value_out(o: Id, _: Sel, c: Id) {
    // SAFETY: a value's type is a string that stays as long as it does.
    let kind = unsafe { CStr::from_ptr(send(o, "objCType", &[]) as *const c_char) }.to_bytes().to_vec();
    let mut b = vec![0u8; crate::invocation::size_of_type(&kind).max(8)];
    send(o, "getValue:", &[b.as_mut_ptr() as usize]);
    let n = |i: usize| f64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap());
    let q = |i: usize| u64::from_le_bytes(b[i * 8..i * 8 + 8].try_into().unwrap());
    let (special, key, said) = match kind.as_slice() {
        k if k.starts_with(b"{CGPoint") || k.starts_with(b"{_NSPoint") => (1, "NS.pointval", format!("{{{}, {}}}", n(0), n(1))),
        k if k.starts_with(b"{CGSize") || k.starts_with(b"{_NSSize") => (2, "NS.sizeval", format!("{{{}, {}}}", n(0), n(1))),
        k if k.starts_with(b"{CGRect") || k.starts_with(b"{_NSRect") => (3, "NS.rectval", format!("{{{{{}, {}}}, {{{}, {}}}}}", n(0), n(1), n(2), n(3))),
        k if k.starts_with(b"{_NSRange") => {
            encode_int(c, q(0) as i64, "NS.rangeval.location");
            encode_int(c, q(1) as i64, "NS.rangeval.length");
            return encode_int(c, 4, "NS.special");
        }
        _ => return raise("NSInvalidArgumentException", "*** -[NSKeyedArchiver encodeValueOfObjCType:at:]: this archiver cannot encode structs"),
    };
    encode(text(&said), c, key);
    encode_int(c, special, "NS.special");
}
extern "C-unwind" fn value_in(_: Id, _: Sel, c: Id) -> Id {
    let words = |key: &str| -> Vec<u8> { string(decode(c, key)).unwrap_or_default().split(|c: char| matches!(c, '{' | '}' | ',') || c.is_whitespace()).filter_map(|p| p.parse::<f64>().ok()).flat_map(f64::to_le_bytes).collect() };
    let (mut b, kind) = match decode_int(c, "NS.special") {
        1 => (words("NS.pointval"), c"{CGPoint=dd}"),
        2 => (words("NS.sizeval"), c"{CGSize=dd}"),
        3 => (words("NS.rectval"), c"{CGRect={CGPoint=dd}{CGSize=dd}}"),
        4 => ([decode_int(c, "NS.rangeval.location"), decode_int(c, "NS.rangeval.length")].iter().flat_map(|v| v.to_le_bytes()).collect(), c"{_NSRange=QQ}"),
        _ => return NIL,
    };
    b.resize(32, 0);
    objc_retain(send(class("NSValue"), "valueWithBytes:objCType:", &[b.as_ptr() as usize, kind.as_ptr() as usize]))
}
extern "C-unwind" fn styled_out(o: Id, _: Sel, c: Id) {
    let whole = send(o, "string", &[]);
    encode(text(&string(whole).unwrap_or_default()), c, "NSString");
    let n = send(o, "length", &[]) as usize;
    let mut all: Vec<Id> = Vec::new();
    let mut runs = Vec::new();
    let mut at = 0;
    while at < n {
        let mut r = [0usize; 2];
        let a = send(o, "attributesAtIndex:effectiveRange:", &[at, r.as_mut_ptr() as usize]);
        let i = all.iter().position(|&b| asks(b, "isEqual:", &[a as usize])).unwrap_or_else(|| {
            all.push(a);
            all.len() - 1
        });
        let len = (r[0] + r[1]).saturating_sub(at).max(1);
        runs.push((len, i));
        at += len;
    }
    match all[..] {
        [] => {}
        [one] => encode(one, c, "NSAttributes"),
        _ => {
            let mut b = Vec::new();
            for mut v in runs.into_iter().flat_map(|r| [r.0, r.1]) {
                while v >= 0x80 {
                    b.push(v as u8 | 0x80);
                    v >>= 7;
                }
                b.push(v as u8);
            }
            encode(array(all), c, "NSAttributes");
            encode(objc_autorelease(nsdata_from_bytes(&b)), c, "NSAttributeInfo");
        }
    }
}
extern "C-unwind" fn styled_in(o: Id, _: Sel, c: Id) -> Id {
    let (words, how, runs) = (decode(c, "NSString"), decode(c, "NSAttributes"), decode(c, "NSAttributeInfo"));
    let words = if words.is_null() { text("") } else { words };
    if runs.is_null() {
        return send(o, "initWithString:attributes:", &[words as usize, how as usize]);
    }
    let made = objc_autorelease(send(send(class("NSMutableAttributedString"), "alloc", &[]), "initWithString:", &[words as usize]));
    let n = send(made, "length", &[]) as usize;
    let all = list(how);
    let (mut numbers, mut v, mut shift) = (Vec::new(), 0usize, 0);
    for b in nsdata_to_vec(runs).unwrap_or_default() {
        v |= ((b & 0x7f) as usize) << shift;
        shift += 7;
        if b < 0x80 {
            numbers.push(std::mem::take(&mut v));
            shift = 0;
        }
    }
    let mut at = 0;
    for r in numbers.chunks_exact(2) {
        let len = r[0].min(n - at);
        if let Some(&a) = all.get(r[1]) {
            send(made, "setAttributes:range:", &[a as usize, at, len]);
        }
        at += len;
    }
    send(o, "initWithAttributedString:", &[made as usize])
}
extern "C-unwind" fn locale_out(o: Id, _: Sel, c: Id) {
    encode(send(o, "localeIdentifier", &[]), c, "NS.identifier");
}
extern "C-unwind" fn locale_in(o: Id, _: Sel, c: Id) -> Id {
    send(o, "initWithLocaleIdentifier:", &[decode(c, "NS.identifier") as usize])
}
extern "C-unwind" fn zone_out(o: Id, _: Sel, c: Id) {
    encode(send(o, "name", &[]), c, "NS.name");
}
extern "C-unwind" fn zone_in(o: Id, _: Sel, c: Id) -> Id {
    send(o, "initWithName:", &[decode(c, "NS.name") as usize])
}
extern "C-unwind" fn calendar_out(o: Id, _: Sel, c: Id) {
    encode(send(o, "calendarIdentifier", &[]), c, "NS.identifier");
    encode(send(o, "timeZone", &[]), c, "NS.timezone");
    encode(send(o, "locale", &[]), c, "NS.locale");
    encode_int(c, send(o, "firstWeekday", &[]) as i64, "NS.firstwkdy");
    encode_int(c, send(o, "minimumDaysInFirstWeek", &[]) as i64, "NS.mindays");
}
extern "C-unwind" fn calendar_in(o: Id, _: Sel, c: Id) -> Id {
    let o = send(o, "initWithCalendarIdentifier:", &[decode(c, "NS.identifier") as usize]);
    for (key, setter) in [("NS.timezone", "setTimeZone:"), ("NS.locale", "setLocale:")] {
        let v = decode(c, key);
        if !v.is_null() {
            send(o, setter, &[v as usize]);
        }
    }
    for (key, setter) in [("NS.firstwkdy", "setFirstWeekday:"), ("NS.mindays", "setMinimumDaysInFirstWeek:")] {
        if has(c, key) {
            send(o, setter, &[decode_int(c, key) as usize]);
        }
    }
    o
}
const PARTS: [&str; 13] = ["era", "year", "month", "day", "hour", "minute", "second", "weekday", "weekdayOrdinal", "quarter", "weekOfMonth", "weekOfYear", "yearForWeekOfYear"];
extern "C-unwind" fn parts_out(o: Id, _: Sel, c: Id) {
    encode(send(o, "calendar", &[]), c, "NS.calendar");
    encode(send(o, "timeZone", &[]), c, "NS.timezone");
    for p in PARTS {
        let v = send(o, p, &[]) as usize;
        if v != NOT_FOUND {
            encode_int(c, v as i64, &format!("NS.{}", p.to_lowercase()));
        }
    }
}
extern "C-unwind" fn parts_in(o: Id, _: Sel, c: Id) -> Id {
    let o = send(o, "init", &[]);
    for (key, setter) in [("NS.calendar", "setCalendar:"), ("NS.timezone", "setTimeZone:")] {
        let v = decode(c, key);
        if !v.is_null() {
            send(o, setter, &[v as usize]);
        }
    }
    for p in PARTS {
        let key = format!("NS.{}", p.to_lowercase());
        if has(c, &key) {
            send(o, &format!("set{}{}:", p[..1].to_uppercase(), &p[1..]), &[decode_int(c, &key) as usize]);
        }
    }
    o
}
extern "C-unwind" fn sort_out(o: Id, _: Sel, c: Id) {
    encode(send(o, "key", &[]), c, "NSKey");
    send(c, "encodeBool:forKey:", &[asks(o, "ascending", &[]) as usize, text("NSAscending") as usize]);
    let s = send(o, "selector", &[]) as *const c_char;
    if !s.is_null() {
        // SAFETY: a selector is a string that stays.
        encode(text(&unsafe { CStr::from_ptr(s) }.to_string_lossy()), c, "NSSelector");
    }
}
extern "C-unwind" fn sort_in(o: Id, _: Sel, c: Id) -> Id {
    let how = string(decode(c, "NSSelector")).unwrap_or_else(|| "compare:".into());
    let up = asks(c, "decodeBoolForKey:", &[text("NSAscending") as usize]);
    send(o, "initWithKey:ascending:selector:", &[decode(c, "NSKey") as usize, up as usize, obuntu_abi_objc::selector::intern_sel(&how) as usize])
}
extern "C-unwind" fn predicate_out(o: Id, _: Sel, c: Id) {
    encode(send(o, "predicateFormat", &[]), c, "NSPredicateFormat");
}
extern "C-unwind" fn predicate_in(_: Id, _: Sel, c: Id) -> Id {
    let f = decode(c, "NSPredicateFormat");
    if f.is_null() { NIL } else { objc_retain(send(class("NSPredicate"), "predicateWithFormat:argumentArray:", &[f as usize, 0])) }
}
extern "C-unwind" fn request_out(o: Id, _: Sel, c: Id) {
    for (m, k) in [("URL", "URL"), ("HTTPMethod", "method"), ("allHTTPHeaderFields", "headers"), ("HTTPBody", "body")] {
        encode(send(o, m, &[]), c, k);
    }
    encode_real(c, asks_real(o, "timeoutInterval"), "timeout");
}
extern "C-unwind" fn request_in(o: Id, _: Sel, c: Id) -> Id {
    let made = send(class("NSMutableURLRequest"), "requestWithURL:", &[decode(c, "URL") as usize]);
    for (k, m) in [("method", "setHTTPMethod:"), ("headers", "setAllHTTPHeaderFields:"), ("body", "setHTTPBody:")] {
        let v = decode(c, k);
        if !v.is_null() {
            send(made, m, &[v as usize]);
        }
    }
    let _ = o;
    send(made, if is_a(o, "NSMutableURLRequest") { "mutableCopy" } else { "copy" }, &[])
}

pub(crate) fn register() {
    let base = define::<()>("NSCoder", "NSObject");
    methods(base, must_have!("encodeValueOfObjCType:at:" "decodeValueOfObjCType:at:" "encodeDataObject:" "decodeDataObject" "encodeObject:" "decodeObject" "encodeObject:forKey:" "decodeObjectForKey:" "containsValueForKey:"
        "encodeBytes:length:" "decodeBytesWithReturnedLength:" "encodeBool:forKey:" "encodeInt:forKey:" "encodeInt32:forKey:" "encodeInt64:forKey:" "encodeInteger:forKey:" "encodeFloat:forKey:" "encodeDouble:forKey:"
        "encodeBytes:length:forKey:" "decodeBoolForKey:" "decodeIntForKey:" "decodeInt32ForKey:" "decodeInt64ForKey:" "decodeIntegerForKey:" "decodeFloatForKey:" "decodeDoubleForKey:" "decodeBytesForKey:returnedLength:"
        "decodeObjectOfClass:forKey:" "decodeObjectOfClasses:forKey:" "versionForClassName:"));
    methods(base, &[("allowsKeyedCoding", no as P), ("requiresSecureCoding", no as P), ("systemVersion", system as P)]);

    let a = define::<Writer>("NSKeyedArchiver", "NSCoder");
    methods(a, &[
        ("init", init_writer_plain as P),
        ("initRequiringSecureCoding:", init_writer as P),
        ("initForWritingWithMutableData:", init_writer_into as P),
        ("encodeObject:forKey:", e_object as P),
        ("encodeConditionalObject:forKey:", e_maybe as P),
        ("encodeBool:forKey:", e_bool as P),
        ("encodeInt:forKey:", e_int as P),
        ("encodeInt32:forKey:", e_int as P),
        ("encodeInt64:forKey:", e_integer as P),
        ("encodeInteger:forKey:", e_integer as P),
        ("encodeFloat:forKey:", e_float as P),
        ("encodeDouble:forKey:", e_double as P),
        ("encodeBytes:length:forKey:", e_bytes as P),
        ("encodePoint:forKey:", e_pair as P),
        ("encodeSize:forKey:", e_pair as P),
        ("encodeRect:forKey:", e_rect as P),
        ("encodeObject:", e_next as P),
        ("encodeRootObject:", e_next as P),
        ("encodeBycopyObject:", e_next as P),
        ("encodeByrefObject:", e_next as P),
        ("encodeConditionalObject:", e_next as P),
        ("encodeDataObject:", e_next as P),
        ("encodePropertyList:", e_next as P),
        ("encodeValueOfObjCType:at:", e_value as P),
        ("encodeBytes:length:", e_next_bytes as P),
        ("finishEncoding", finish as P),
        ("encodedData", encoded as P),
        ("outputFormat", w_format as P),
        ("setOutputFormat:", w_set_format as P),
        ("requiresSecureCoding", w_secure as P),
        ("setRequiresSecureCoding:", w_set_secure as P),
        ("delegate", w_delegate as P),
        ("setDelegate:", w_set_delegate as P),
        ("setClassName:forClass:", w_set_name as P),
        ("classNameForClass:", w_name as P),
        ("allowsKeyedCoding", yes as P),
    ]);
    class_methods(a, &[
        ("archivedDataWithRootObject:requiringSecureCoding:error:", with_root as P),
        ("archivedDataWithRootObject:", with_root_old as P),
        ("archiveRootObject:toFile:", root_to_file as P),
        ("setClassName:forClass:", set_shared_name as P),
    ]);

    let u = define::<Reader>("NSKeyedUnarchiver", "NSCoder");
    methods(u, &[
        ("initForReadingFromData:error:", init_reader as P),
        ("initForReadingWithData:", init_reader_old as P),
        ("containsValueForKey:", d_contains as P),
        ("decodeObjectForKey:", d_object as P),
        ("decodePropertyListForKey:", d_object as P),
        ("decodeObjectOfClass:forKey:", d_object_of as P),
        ("decodeObjectOfClasses:forKey:", d_object_of_many as P),
        ("decodeArrayOfObjectsOfClass:forKey:", d_array_of as P),
        ("decodeArrayOfObjectsOfClasses:forKey:", d_array_of_many as P),
        ("decodeTopLevelObjectForKey:error:", d_top_object as P),
        ("decodeTopLevelObjectOfClass:forKey:error:", d_top_object_of as P),
        ("decodeBoolForKey:", d_bool as P),
        ("decodeIntForKey:", d_int as P),
        ("decodeInt32ForKey:", d_int as P),
        ("decodeInt64ForKey:", d_integer as P),
        ("decodeIntegerForKey:", d_integer as P),
        ("decodeFloatForKey:", d_float as P),
        ("decodeDoubleForKey:", d_double as P),
        ("decodeBytesForKey:returnedLength:", d_bytes as P),
        ("decodePointForKey:", d_pair as P),
        ("decodeSizeForKey:", d_pair as P),
        ("decodeRectForKey:", d_rect as P),
        ("decodeObject", d_next as P),
        ("decodeDataObject", d_next as P),
        ("decodePropertyList", d_next as P),
        ("decodeValueOfObjCType:at:", d_value as P),
        ("decodeValueOfObjCType:at:size:", d_value as P),
        ("decodeBytesWithReturnedLength:", d_next_bytes as P),
        ("finishDecoding", finish_reading as P),
        ("requiresSecureCoding", r_secure as P),
        ("setRequiresSecureCoding:", r_set_secure as P),
        ("decodingFailurePolicy", r_policy as P),
        ("setDecodingFailurePolicy:", r_set_policy as P),
        ("failWithError:", fail as P),
        ("error", r_error as P),
        ("delegate", r_delegate as P),
        ("setDelegate:", r_set_delegate as P),
        ("setClass:forClassName:", r_set_class as P),
        ("classForClassName:", r_class as P),
        ("versionForClassName:", version_of as P),
        ("allowsKeyedCoding", yes as P),
    ]);
    class_methods(u, &[
        ("unarchivedObjectOfClass:fromData:error:", root_of as P),
        ("unarchivedObjectOfClasses:fromData:error:", root_of_many as P),
        ("unarchivedArrayOfObjectsOfClass:fromData:error:", root_array as P),
        ("unarchivedDictionaryWithKeysOfClass:objectsOfClass:fromData:error:", root_dictionary as P),
        ("unarchiveObjectWithData:", root_old as P),
        ("unarchiveObjectWithFile:", root_file as P),
        ("unarchiveTopLevelObjectWithData:error:", root_top as P),
        ("setClass:forClassName:", set_shared_class as P),
    ]);

    let o = class("NSObject");
    methods(o, &[
        ("replacementObjectForCoder:", itself_for as P),
        ("replacementObjectForKeyedArchiver:", itself_for as P),
        ("awakeAfterUsingCoder:", itself_for as P),
        ("classForKeyedArchiver", own_class as P),
        ("autoContentAccessingProxy", itself as P),
    ]);
    class_methods(o, &[("classForKeyedUnarchiver", itself as P)]);
    for (name, out, into) in [
        ("NSArray", array_out as P, array_in as P),
        ("NSSet", set_out as P, array_in as P),
        ("NSOrderedSet", ordered_out as P, array_in as P),
        ("NSDictionary", dictionary_out as P, dictionary_in as P),
        ("NSString", string_out as P, string_in as P),
        ("NSData", data_out as P, data_in as P),
        ("NSDate", date_out as P, date_in as P),
        ("NSURL", url_out as P, url_in as P),
        ("NSNull", null_out as P, null_in as P),
        ("NSUUID", uuid_out as P, uuid_in as P),
        ("NSError", error_out as P, error_in as P),
        ("NSIndexSet", indexes_out as P, indexes_in as P),
        ("NSValue", value_out as P, value_in as P),
        ("NSAttributedString", styled_out as P, styled_in as P),
        ("NSLocale", locale_out as P, locale_in as P),
        ("NSTimeZone", zone_out as P, zone_in as P),
        ("NSCalendar", calendar_out as P, calendar_in as P),
        ("NSDateComponents", parts_out as P, parts_in as P),
        ("NSSortDescriptor", sort_out as P, sort_in as P),
        ("NSPredicate", predicate_out as P, predicate_in as P),
        ("NSURLRequest", request_out as P, request_in as P),
    ] {
        methods(class(name), &[("encodeWithCoder:", out), ("initWithCoder:", into)]);
        class_methods(class(name), &[("supportsSecureCoding", yes as P)]);
    }
    // Written as the public class, whatever class of ours it is.
    macro_rules! written_as {
        ($($class:literal $mutable:literal),*) => {$({
            extern "C-unwind" fn f(o: Id, _: Sel) -> Id {
                let own = object_getClass(o) as Id;
                if $mutable != "" && is_a(o, $mutable) {
                    if name_of(own).starts_with("_") { class($mutable) } else { own }
                } else if name_of(own).starts_with("_") || name_of(own).starts_with("NSConstant") {
                    class($class)
                } else {
                    own
                }
            }
            methods(class($class), &[("classForCoder", f as P)]);
        })*};
    }
    written_as!("NSArray" "NSMutableArray", "NSDictionary" "NSMutableDictionary", "NSString" "NSMutableString", "NSData" "NSMutableData", "NSSet" "NSMutableSet", "NSAttributedString" "NSMutableAttributedString");
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_objc::runtime::{class_addMethod, objc_allocateClassPair, objc_registerClassPair};
    use obuntu_abi_objc::selector::intern_sel;

    extern "C-unwind" fn thing_out(o: Id, _: Sel, c: Id) {
        encode(o, c, "me");
        encode_int(c, 42, "n");
        encode_real(c, 0.5, "half");
        e_next(c, std::ptr::null(), text("first"));
        e_next(c, std::ptr::null(), text("second"));
        send(c, "encodeConditionalObject:forKey:", &[text("nobody else has this") as usize, text("maybe") as usize]);
    }
    extern "C-unwind" fn thing_in(o: Id, _: Sel, c: Id) -> Id {
        assert_eq!((decode(c, "me"), decode_int(c, "n"), decode_real(c, "half")), (o, 42, 0.5));
        assert_eq!([d_next(c, std::ptr::null()), d_next(c, std::ptr::null())].map(|s| string(s).unwrap()), ["first", "second"]);
        assert!(decode(c, "maybe").is_null());
        o
    }

    #[test]
    fn graphs_come_back_as_they_were() {
        crate::init_foundation_classes();
        let c = objc_allocateClassPair(class("NSObject") as *const ObjcClass, c"ArchiveTestThing".as_ptr(), 8);
        class_addMethod(c, intern_sel("encodeWithCoder:"), thing_out as P, c"v@:@".as_ptr());
        class_addMethod(c, intern_sel("initWithCoder:"), thing_in as P, c"@@:@".as_ptr());
        objc_registerClassPair(c);
        let thing = objc_autorelease(send(c as Id, "new", &[]));
        let rect = [1.0f64, 2.0, 3.0, 4.5];
        let value = send(class("NSValue"), "valueWithBytes:objCType:", &[rect.as_ptr() as usize, c"{CGRect={CGPoint=dd}{CGSize=dd}}".as_ptr() as usize]);
        let styled = objc_autorelease(send(send(class("NSMutableAttributedString"), "alloc", &[]), "initWithString:", &[text("red and blue") as usize]));
        send(styled, "addAttribute:value:range:", &[text("color") as usize, text("red") as usize, 0, 3]);
        let indexes = send(class("NSMutableIndexSet"), "indexSet", &[]);
        for i in [1, 2, 3, 900] {
            send(indexes, "addIndex:", &[i]);
        }
        let url = send(class("NSURL"), "URLWithString:", &[text("https://example.com/a?b=c") as usize]);
        let date = objc_autorelease(crate::url_date::nsdate_from_reference(1234.25));
        let number = |n: usize| send(class("NSNumber"), "numberWithInteger:", &[n]);
        let all = [text("słowo"), number(7), send(class("NSNumber"), "numberWithBool:", &[1]), value, styled, indexes, url, date, array(vec![text("in"), number(3)]), send(class("NSNull"), "null", &[]), thing];
        let keys: Vec<Id> = (0..all.len()).map(|i| text(&i.to_string())).collect();
        let d = send(class("NSDictionary"), "dictionaryWithObjects:forKeys:", &[array(all.to_vec()) as usize, array(keys.clone()) as usize]);
        let data = archived(d, false);
        assert!(nsdata_to_vec(data).unwrap().starts_with(b"bplist00"));
        let back = root(data, vec![class("NSDictionary")], false, std::ptr::null_mut());
        let missing: Vec<usize> = (0..all.len()).filter(|&i| send(back, "objectForKey:", &[keys[i] as usize]).is_null()).collect();
        assert!(missing.is_empty(), "{missing:?}");
        for (k, v) in keys.iter().zip(all).take(all.len() - 1) {
            let b = send(back, "objectForKey:", &[*k as usize]);
            let same = asks(v, "isEqual:", &[b as usize]);
            assert!(same, "{:?} {:?}", string(send(v, "description", &[])), string(send(b, "description", &[])));
        }
        let mut error = NIL;
        assert!(root(data, vec![class("NSArray")], true, &mut error).is_null());
        assert!(!error.is_null());
    }
}
