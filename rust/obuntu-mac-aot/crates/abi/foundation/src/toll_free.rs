//! Core Foundation's objects as Foundation's, and the other way round.
//!
//! An app may pass either where the other is meant. A C function that is given one of our
//! objects asks it, or reads a Core Foundation object with the same in it. A method that is
//! sent to a Core Foundation object finds what it needs in an object of ours that goes with
//! it; what either side changes is brought over before the other is read.

use crate::collections::{ArrayPayload, DictPayload};
use crate::strings::{nsmutablestring_from_str, nsstring_from_str, nsstring_to_string};
use crate::support::*;
use crate::values::{DataPayload, NumberVal};
use obuntu_abi_darwin::bridging::{self, Bridge};
use obuntu_abi_darwin::{cf, cf_extra as cx, cf_fd, sysctl};
use obuntu_abi_objc::dispatch::objc_release;
use obuntu_abi_objc::runtime::is_objc_object;
use std::cell::Cell;
use obuntu_abi_darwin::fast::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;

pub type Ref = *const c_void;
const ALLOC: Ref = std::ptr::null();

pub(crate) fn register() {
    bridging::set_bridge(Bridge { mirror: as_theirs, type_id, ask, settle, gone });
}

fn is_object(p: Ref) -> bool {
    // Literals an app has in it are not among the objects that are counted.
    is_objc_object(p) || !obuntu_abi_objc::runtime::object_getClass(p).is_null()
}
/// The classes both know, the more particular ones first.
const TYPES: [(&str, usize); 12] = [
    ("NSString", cx::CF_TYPE_ID_STRING),
    ("NSNumber", cx::CF_TYPE_ID_NUMBER),
    ("NSArray", cx::CF_TYPE_ID_ARRAY),
    ("NSDictionary", cx::CF_TYPE_ID_DICTIONARY),
    ("NSData", cx::CF_TYPE_ID_DATA),
    ("NSURL", cx::CF_TYPE_ID_URL),
    ("NSDate", cx::CF_TYPE_ID_DATE),
    ("NSSet", cx::CF_TYPE_ID_SET),
    ("NSError", cx::CF_TYPE_ID_ERROR),
    ("NSLocale", cx::CF_TYPE_ID_LOCALE),
    ("NSTimeZone", cx::CF_TYPE_ID_TIMEZONE),
    ("NSCharacterSet", cx::CF_TYPE_ID_CHARSET),
];
/// Classes of other frameworks that are Core Foundation types, with their numbers.
static MORE: std::sync::RwLock<Vec<(&'static str, usize)>> = std::sync::RwLock::new(Vec::new());
/// Has `CFGetTypeID` know the objects of a class. The number is above Core Foundation's own.
pub fn add_type(class: &'static str, id: usize) {
    MORE.write().unwrap_or_else(|e| e.into_inner()).push((class, id));
}
fn is_of_others(kind: usize) -> bool {
    kind >= 200
}
fn type_id(p: Ref) -> usize {
    if !is_object(p) {
        return 0;
    }
    if let Some(t) = MORE.read().unwrap_or_else(|e| e.into_inner()).iter().find(|t| is_a(p as Id, t.0)) {
        return t.1;
    }
    match TYPES.iter().find(|t| is_a(p as Id, t.0)).map_or(0, |t| t.1) {
        cx::CF_TYPE_ID_NUMBER if matches!(crate::values::nsnumber_to_val(p), Some(NumberVal::Bool(_))) => cx::CF_TYPE_ID_BOOLEAN,
        t => t,
    }
}
fn ask(p: Ref, message: &str, args: &[usize]) -> Option<usize> {
    (is_objc_object(p) || is_object(p)).then(|| send(p as Id, message, args) as usize)
}

// ---------------------------------------------------------------- Ours read as theirs

/// Released with the object it was made for.
#[derive(Default)]
struct Mirror(usize);
impl Drop for Mirror {
    fn drop(&mut self) {
        sysctl::cf_release(self.0 as *mut c_void);
    }
}
fn as_theirs(p: Ref) -> Ref {
    let kind = type_id(p);
    if kind == 0 || is_of_others(kind) {
        return p;
    }
    let o = p as Id;
    if kind == cx::CF_TYPE_ID_BOOLEAN {
        return if asks(o, "boolValue", &[]) { cf::K_CF_BOOLEAN_TRUE.0 } else { cf::K_CF_BOOLEAN_FALSE.0 };
    }
    // Only our own classes are known not to change.
    const FIXED: [&str; 12] = ["NSString", "NSNumber", "NSArray", "NSDictionary", "NSData", "NSURL", "NSDate", "NSSet", "NSError", "NSLocale", "NSTimeZone", "NSCharacterSet"];
    let of = unsafe { std::ffi::CStr::from_ptr(obuntu_abi_objc::runtime::class_getName(obuntu_abi_objc::runtime::object_getClass(p))) };
    if !is_objc_object(p) || !FIXED.iter().any(|c| c.as_bytes() == of.to_bytes()) {
        return objc_autorelease(make_theirs(o, kind));
    }
    let holder = crate::props::companion::<Mirror>(o, "mirror");
    let known = with::<Mirror, _>(holder, |m| m.0);
    if known != 0 {
        return known as Ref;
    }
    let made = make_theirs(o, kind);
    let kept = with::<Mirror, _>(holder, |m| {
        if m.0 == 0 {
            m.0 = made as usize;
        }
        m.0
    });
    if kept != made as usize {
        sysctl::cf_release(made);
    }
    kept as Ref
}
fn string_of(s: &str) -> Id {
    cx::cf_string_create_with_bytes(ALLOC, s.as_ptr(), s.len() as isize, 0x0800_0100, false)
}
fn make_theirs(o: Id, kind: usize) -> Id {
    let words = |v: &[Id]| v.iter().map(|&p| p as Ref).collect::<Vec<Ref>>();
    match kind {
        cx::CF_TYPE_ID_STRING => string_of(&nsstring_to_string(o).unwrap_or_default()),
        cx::CF_TYPE_ID_NUMBER => match crate::values::nsnumber_to_val(o) {
            Some(NumberVal::Double(d)) => cf::cf_number_create(ALLOC, 6, &d as *const f64 as Ref),
            v => {
                let n = match v {
                    Some(NumberVal::Int(i)) => i,
                    Some(NumberVal::UInt(u)) => u as i64,
                    _ => send(o, "longLongValue", &[]) as i64,
                };
                cf::cf_number_create(ALLOC, 4, &n as *const i64 as Ref)
            }
        },
        cx::CF_TYPE_ID_ARRAY => {
            let all = words(&elements(o));
            cf::cf_array_create(ALLOC, all.as_ptr(), all.len() as isize, &cx::K_CF_TYPE_ARRAY_CALLBACKS as *const _ as Ref)
        }
        cx::CF_TYPE_ID_SET => {
            let all = words(&elements(send(o, "allObjects", &[])));
            cf::cf_set_create(ALLOC, all.as_ptr(), all.len() as isize, cx::k_cf_type_dict_key_callbacks_ptr())
        }
        cx::CF_TYPE_ID_DICTIONARY => {
            let keys = elements(send(o, "allKeys", &[]));
            let values: Vec<Id> = keys.iter().map(|&k| send(o, "objectForKey:", &[k as usize])).collect();
            let (k, v) = (words(&keys), words(&values));
            cf::cf_dict_create(ALLOC, k.as_ptr(), v.as_ptr(), k.len() as isize, cx::k_cf_type_dict_key_callbacks_ptr(), &cx::K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as Ref)
        }
        cx::CF_TYPE_ID_DATA => sysctl::cf_data_create(ALLOC, send(o, "bytes", &[]) as *const u8, send(o, "length", &[]) as isize),
        cx::CF_TYPE_ID_DATE => cf_fd::cf_date_create(ALLOC, asks_real(o, "timeIntervalSinceReferenceDate")),
        cx::CF_TYPE_ID_URL => cx::cf_url_create_with_string(ALLOC, send(o, "absoluteString", &[]), std::ptr::null()),
        cx::CF_TYPE_ID_ERROR => {
            let said = |m: &str| string(send(o, m, &[])).unwrap_or_default();
            bridging::error(&said("domain"), send(o, "code", &[]) as isize, &said("localizedDescription"))
        }
        _ => bridging::charset(&crate::values::nsdata_to_vec(send(o, "bitmapRepresentation", &[])).unwrap_or_default()),
    }
}
/// What an array has in it, one of the app's own class too.
fn elements(a: Id) -> Vec<Id> {
    crate::collections::nsarray_to_vec(a).unwrap_or_else(|| (0..send(a, "count", &[]) as usize).map(|i| send(a, "objectAtIndex:", &[i])).collect())
}

// ---------------------------------------------------------------- Theirs used as ours

struct Pair {
    ours: usize,
    /// What was in each when they last had the same in them.
    seen: (Content, Content),
}
static PAIRS: Mutex<Option<HashMap<usize, Pair>>> = Mutex::new(None);
fn pairs<R>(f: impl FnOnce(&mut HashMap<usize, Pair>) -> R) -> R {
    f(PAIRS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default())
}
thread_local! {
    /// One of theirs is being read here for its mirror, as it is.
    static AT_IT: Cell<bool> = const { Cell::new(false) };
}
fn as_it_is<R>(f: impl FnOnce() -> R) -> R {
    let before = AT_IT.replace(true);
    let r = f();
    AT_IT.set(before);
    r
}

#[derive(Clone, PartialEq, Default)]
enum Content {
    #[default]
    None,
    Items(Vec<usize>),
    Entries(Vec<(usize, usize)>),
    Bytes(Vec<u8>),
    Text(String),
}
fn of_theirs(p: Ref) -> Content {
    as_it_is(|| match cx::cf_get_type_id(p) {
        cx::CF_TYPE_ID_ARRAY => Content::Items((0..cf::cf_array_get_count(p)).map(|i| cf::cf_array_get_value_at_index(p, i) as usize).collect()),
        cx::CF_TYPE_ID_SET => {
            let mut all = vec![std::ptr::null(); cf::cf_set_get_count(p) as usize];
            cf::cf_set_get_values(p, all.as_mut_ptr());
            Content::Items(all.into_iter().map(|v| v as usize).collect())
        }
        cx::CF_TYPE_ID_DICTIONARY => {
            let n = cf::cf_dict_get_count(p) as usize;
            let (mut k, mut v) = (vec![std::ptr::null(); n], vec![std::ptr::null(); n]);
            cx::cf_dictionary_get_keys_and_values(p, k.as_mut_ptr(), v.as_mut_ptr());
            Content::Entries(k.into_iter().zip(v).map(|(k, v)| (k as usize, v as usize)).collect())
        }
        cx::CF_TYPE_ID_DATA => {
            let (b, n) = (sysctl::cf_data_get_byte_ptr(p), sysctl::cf_data_get_length(p) as usize);
            Content::Bytes(if n == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(b, n) }.to_vec() })
        }
        cx::CF_TYPE_ID_STRING => Content::Text(nsstring_to_string(p).unwrap_or_default()),
        _ => Content::None,
    })
}
fn of_ours(o: Id) -> Content {
    use crate::payload::payload_ref;
    if let Some(a) = unsafe { payload_ref::<ArrayPayload>(o) } {
        return Content::Items(a.0.lock().unwrap().clone());
    }
    if let Some(d) = unsafe { payload_ref::<DictPayload>(o) } {
        return Content::Entries(d.0.lock().unwrap().clone());
    }
    if let Some(d) = unsafe { payload_ref::<DataPayload>(o) } {
        return Content::Bytes(d.0.lock().unwrap().clone());
    }
    nsstring_to_string(o).map_or(Content::None, Content::Text)
}
fn put_theirs(p: Id, c: &Content) {
    as_it_is(|| match c {
        Content::Items(all) => {
            let array = cx::cf_get_type_id(p) == cx::CF_TYPE_ID_ARRAY;
            // What stays in it is not to go with the others.
            all.iter().for_each(|&v| { sysctl::cf_retain(v as Id); });
            if array { cf::cf_array_remove_all_values(p) } else { cf::cf_set_remove_all_values(p) }
            for &v in all {
                if array { cf::cf_array_append_value(p, v as Ref) } else { cf::cf_set_add_value(p, v as Ref) }
                sysctl::cf_release(v as Id);
            }
        }
        Content::Entries(all) => {
            all.iter().for_each(|&(k, v)| [k, v].into_iter().for_each(|o| { sysctl::cf_retain(o as Id); }));
            cx::cf_dictionary_remove_all_values(p);
            for &(k, v) in all {
                cf::cf_dict_set_value(p, k as Ref, v as Ref);
                [k, v].into_iter().for_each(|o| sysctl::cf_release(o as Id));
            }
        }
        Content::Bytes(b) => bridging::put_data(p, b),
        Content::Text(t) => bridging::put_text(p, t),
        Content::None => {}
    })
}
fn put_ours(o: Id, c: &Content) {
    use crate::payload::payload_ref;
    let keep = |v: usize| {
        objc_retain(v as Id);
    };
    match c {
        Content::Items(all) => {
            all.iter().copied().for_each(keep);
            let old = unsafe { payload_ref::<ArrayPayload>(o) }.map(|a| std::mem::replace(&mut *a.0.lock().unwrap(), all.clone().into()));
            old.into_iter().flatten().for_each(|v| objc_release(v as Id));
        }
        Content::Entries(all) => {
            all.iter().for_each(|&(k, v)| [k, v].into_iter().for_each(keep));
            let old = unsafe { payload_ref::<DictPayload>(o) }.map(|d| std::mem::replace(&mut *d.0.lock().unwrap(), all.clone().into()));
            old.into_iter().flatten().for_each(|(k, v)| [k, v].into_iter().for_each(|o| objc_release(o as Id)));
        }
        Content::Bytes(b) => {
            if let Some(d) = unsafe { payload_ref::<DataPayload>(o) } {
                b.clone_into(&mut d.0.lock().unwrap());
            }
        }
        Content::Text(t) => crate::strings::put_text(o, t),
        Content::None => {}
    }
}
/// Brings what one side changed over to the other.
fn settle(p: Ref) {
    if AT_IT.get() {
        return;
    }
    let Some((ours, seen)) = pairs(|m| m.get_mut(&(p as usize)).map(|x| (x.ours as Id, std::mem::take(&mut x.seen)))) else { return };
    let (theirs, mut own) = (of_theirs(p), of_ours(ours));
    if own != seen.1 {
        put_theirs(p as Id, &own);
    } else if theirs != seen.0 {
        put_ours(ours, &theirs);
        own = of_ours(ours);
    }
    let theirs = of_theirs(p);
    pairs(|m| m.get_mut(&(p as usize)).map(|x| x.seen = (theirs, own)));
}
fn gone(p: Ref) {
    if let Some(x) = pairs(|m| m.remove(&(p as usize))) {
        objc_release(x.ours as Id);
    }
}

/// The object of ours that has what is in one of theirs; `None` if it is not one.
pub(crate) fn mirror_of(p: Ref) -> Option<Id> {
    if (p as usize) < 0x1000 || p as usize & 7 != 0 || !bridging::is_ours(p) {
        return None;
    }
    let known = pairs(|m| m.get(&(p as usize)).map(|x| x.ours as Id));
    if let Some(o) = known {
        if bridging::is_mutable(p) {
            settle(p);
        }
        return Some(o);
    }
    let made = make_ours(p)?;
    bridging::is_used();
    let seen = if bridging::is_mutable(p) { (of_theirs(p), of_ours(made)) } else { Default::default() };
    let kept = pairs(|m| m.entry(p as usize).or_insert(Pair { ours: made as usize, seen }).ours as Id);
    if kept != made {
        objc_release(made);
    }
    Some(kept)
}
/// Has a reference to give away.
fn make_ours(p: Ref) -> Option<Id> {
    use crate::payload::alloc_with_payload;
    let changes = bridging::is_mutable(p);
    let content = of_theirs(p);
    let class = |fixed: &str, other: &str| crate::payload::get_class(if changes { other } else { fixed });
    let kept = |v: &usize| {
        objc_retain(*v as Id);
    };
    Some(match cx::cf_get_type_id(p) {
        cx::CF_TYPE_ID_STRING => {
            let Content::Text(t) = content else { return None };
            if changes { nsmutablestring_from_str(&t) } else { nsstring_from_str(&t) }
        }
        kind @ (cx::CF_TYPE_ID_ARRAY | cx::CF_TYPE_ID_SET) => {
            let Content::Items(all) = content else { return None };
            all.iter().for_each(kept);
            let c = if kind == cx::CF_TYPE_ID_ARRAY { class("NSArray", "NSMutableArray") } else { class("NSSet", "NSMutableSet") };
            alloc_with_payload(c, ArrayPayload(Mutex::new(all.into())))
        }
        cx::CF_TYPE_ID_DICTIONARY => {
            let Content::Entries(all) = content else { return None };
            all.iter().for_each(|(k, v)| [k, v].into_iter().for_each(kept));
            alloc_with_payload(class("NSDictionary", "NSMutableDictionary"), DictPayload(Mutex::new(all.into())))
        }
        cx::CF_TYPE_ID_DATA => {
            let Content::Bytes(b) = content else { return None };
            alloc_with_payload(class("NSData", "NSMutableData"), DataPayload(Mutex::new(b)))
        }
        cx::CF_TYPE_ID_BOOLEAN => crate::values::nsnumber_bool(cf::cf_boolean_get_value(p)),
        cx::CF_TYPE_ID_NUMBER => {
            let (mut i, mut d) = (0i64, 0f64);
            if cf::cf_number_is_float_type(p) {
                cf::cf_number_get_value(p, 6, &mut d as *mut f64 as Id);
                crate::values::nsnumber_double(d)
            } else {
                cf::cf_number_get_value(p, 4, &mut i as *mut i64 as Id);
                crate::values::nsnumber_int(i)
            }
        }
        cx::CF_TYPE_ID_DATE => crate::url_date::nsdate_from_reference(cf_fd::cf_date_get_absolute_time(p)),
        cx::CF_TYPE_ID_URL => crate::url::nsurl_from_string(&nsstring_to_string(cx::cf_url_get_string(p)).unwrap_or_default()),
        cx::CF_TYPE_ID_ERROR => {
            let (domain, code, said) = bridging::error_parts(p)?;
            crate::extras::nserror_new(&domain, code, &said)
        }
        cx::CF_TYPE_ID_CHARSET => {
            let bits = cf_fd::cf_character_set_create_bitmap_rep(ALLOC, p);
            let made = given(send(support_class("NSCharacterSet"), "characterSetWithBitmapRepresentation:", &[bits as usize]));
            sysctl::cf_release(bits);
            made
        }
        cx::CF_TYPE_ID_BUNDLE => {
            let url = cf::cf_bundle_copy_bundle_url(p);
            let made = given(send(support_class("NSBundle"), "bundleWithURL:", &[url as usize]));
            sysctl::cf_release(url);
            made
        }
        _ => return None,
    })
    .filter(|m| !m.is_null())
}
fn support_class(name: &str) -> Id {
    crate::support::class(name)
}
fn given(o: Id) -> Id {
    objc_retain(o)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(n: i64) -> Id {
        cf::cf_number_create(ALLOC, 4, &n as *const i64 as Ref)
    }
    fn theirs(changes: bool) -> Id {
        let (k, v) = (cx::k_cf_type_dict_key_callbacks_ptr(), &cx::K_CF_TYPE_DICT_VALUE_CALLBACKS as *const _ as Ref);
        let d = cf::cf_dict_create_mutable(ALLOC, 0, k, v);
        cf::cf_dict_set_value(d, string_of("one"), number(1));
        cf::cf_dict_set_value(d, string_of("word"), string_of("said"));
        if changes { d } else { cf_fd::cf_dict_create_copy(ALLOC, d) }
    }

    #[test]
    fn c_functions_read_our_objects() {
        crate::init_foundation_classes();
        let a = array(vec![text("x"), text("y")]);
        assert_eq!(cf::cf_array_get_count(a), 2);
        assert_eq!(string(cf::cf_array_get_value_at_index(a, 1) as Id).as_deref(), Some("y"));
        assert!(cf::cf_array_get_value_at_index(a, 2).is_null());
        assert_eq!(cx::cf_get_type_id(a), cx::CF_TYPE_ID_ARRAY);
        let d = send(send(class("NSMutableDictionary"), "alloc", &[]), "init", &[]);
        cf::cf_dict_set_value(d, text("k"), a);
        assert_eq!(cf::cf_dict_get_value(d, string_of("k")), a as Ref);
        assert_eq!(send(d, "count", &[]) as usize, 1);
        let (mut k, mut v) = ([std::ptr::null()], [std::ptr::null()]);
        cx::cf_dictionary_get_keys_and_values(d, k.as_mut_ptr(), v.as_mut_ptr());
        assert_eq!((string(k[0] as Id).as_deref(), v[0]), (Some("k"), a as Ref));
        let n = crate::values::nsnumber_double(2.5);
        let mut out = 0f64;
        assert!(cf::cf_number_get_value(n, 13, &mut out as *mut f64 as Id) && out == 2.5);
        assert!(cx::cf_equal(text("same"), string_of("same")) && cx::cf_equal(a, array(vec![string_of("x"), string_of("y")])));
        assert_eq!(cx::cf_get_type_id(crate::values::nsnumber_bool(true)), cx::CF_TYPE_ID_BOOLEAN);
        let b = crate::values::nsdata_from_bytes(b"abc");
        assert_eq!((sysctl::cf_data_get_length(b), unsafe { *sysctl::cf_data_get_byte_ptr(b) }), (3, b'a'));
        assert_eq!(cf_fd::cf_date_get_absolute_time(crate::url_date::nsdate_from_reference(9.0)), 9.0);
        // Their own arrays are read as before, and as ours.
        let v = [number(7) as Ref, number(9) as Ref];
        let own = cf::cf_array_create(ALLOC, v.as_ptr(), 2, &cx::K_CF_TYPE_ARRAY_CALLBACKS as *const _ as Ref);
        assert_eq!([0, 1, 2].map(|i| cf::cf_array_get_value_at_index(own, i)), [v[0], v[1], std::ptr::null()]);
        assert_eq!(send(own, "objectAtIndex:", &[1]) as Ref, v[1]);
    }

    #[test]
    fn methods_read_their_objects() {
        crate::init_foundation_classes();
        let d = theirs(false);
        assert_eq!(send(d, "count", &[]) as usize, 2);
        assert_eq!(send(send(d, "objectForKey:", &[text("one") as usize]), "integerValue", &[]) as usize, 1);
        assert_eq!(string(send(d, "objectForKey:", &[text("word") as usize])).as_deref(), Some("said"));
        let copy = send(d, "mutableCopy", &[]);
        sysctl::cf_release(d);
        assert_eq!(string(send(copy, "objectForKey:", &[text("word") as usize])).as_deref(), Some("said"), "what was copied stays");
        let b = sysctl::cf_data_create(ALLOC, b"secret".as_ptr(), 6);
        assert_eq!(send(b, "length", &[]) as usize, 6);
        assert_eq!(crate::values::nsdata_to_vec(b).as_deref(), Some(&b"secret"[..]));
        assert_eq!(asks_real(cf_fd::cf_date_create(ALLOC, 7.0), "timeIntervalSinceReferenceDate"), 7.0);
        assert!(asks(cf::K_CF_BOOLEAN_TRUE.0 as Id, "boolValue", &[]));
        let e = bridging::error("d", 5, "why");
        assert_eq!((send(e, "code", &[]) as usize, string(send(e, "localizedDescription", &[])).as_deref()), (5, Some("why")));
    }

    #[test]
    fn changes_go_both_ways() {
        crate::init_foundation_classes();
        let d = theirs(true);
        send(d, "setObject:forKey:", &[text("new") as usize, text("two") as usize]);
        assert_eq!(cf::cf_dict_get_count(d), 3);
        assert_eq!(string(cf::cf_dict_get_value(d, string_of("two")) as Id).as_deref(), Some("new"));
        cx::cf_dictionary_remove_value(d, string_of("one"));
        assert_eq!(send(d, "count", &[]) as usize, 2);
        assert!(send(d, "objectForKey:", &[text("one") as usize]).is_null());
        let s = cx::cf_string_create_mutable(ALLOC, 0);
        send(s, "appendString:", &[text("ab") as usize]);
        sysctl::cf_string_append(s, string_of("cd"));
        send(s, "appendString:", &[text("é") as usize]);
        assert_eq!((string(s).as_deref(), sysctl::cf_string_get_length(s)), (Some("abcdé"), 5));
    }

    /// Kept and let go of from either side, an object is gone when nothing has it.
    #[test]
    fn both_sides_count_the_same_references() {
        crate::init_foundation_classes();
        let n = number(12);
        objc_retain(n);
        assert_eq!(sysctl::cf_get_retain_count(n), 2);
        let a = crate::collections::nsarray_from_vec(vec![n]);
        assert_eq!(sysctl::cf_get_retain_count(n), 3);
        objc_release(a);
        objc_release(n);
        assert_eq!(sysctl::cf_get_retain_count(n), 1);
        send(n, "integerValue", &[]);
        assert!(pairs(|m| m.contains_key(&(n as usize))));
        objc_release(n);
        assert!(!pairs(|m| m.contains_key(&(n as usize))));
    }
}
