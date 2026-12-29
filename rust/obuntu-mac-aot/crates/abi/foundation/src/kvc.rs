//! Key-value coding and observing: values by name, and being told when they change.
//!
//! A key is looked for the way Apple documents it: a method to get or set it, then a variable
//! of the object. Numbers and structures are put in objects and taken out of them by the type
//! their method or variable was compiled with. A setter tells observers of what it changes by
//! itself: it is put behind a small piece of code that does so, once its key is observed.

use crate::extras::raise;
use crate::invocation::{call_typed, size_of_type};
use crate::support::*;
use obuntu_abi_darwin::guest_call::GuestRect;
use obuntu_abi_objc::dispatch::guest_imps_are_hooked;
use obuntu_abi_objc::ivar::{class_getInstanceVariable, ivar_getOffset, ivar_getTypeEncoding};
use obuntu_abi_objc::method::{class_getInstanceMethod, method_getImplementation, method_setImplementation, recorded_type_encoding, ObjcMethod};
use obuntu_abi_objc::runtime::{class_getMethodImplementation, is_objc_object, object_getClass};
use obuntu_abi_objc::selector::intern_sel;
use std::collections::{HashMap, HashSet};
use std::ffi::{c_void, CStr};
use std::sync::{Mutex, MutexGuard};

// ---------------------------------------------------------------- Types

/// Properties of our own classes that are not objects. Those of an app say so themselves.
const TRUTHS: &str = "hidden enabled editable selectable bordered bezeled transparent continuous drawsBackground visible key main zoomed miniaturized opaque flipped highlighted selected allowsMixedState \
    released movable movableByWindowBackground hasShadow ignoresMouseEvents releasedWhenClosed hidesOnDeactivate canHide indeterminate displayedWhenStopped usesThreadedAnimation vertical allowsTickMarkValuesOnly \
    allowsMultipleSelection allowsEmptySelection allowsColumnSelection allowsColumnReordering allowsColumnResizing usesAlternatingRowBackgroundColors separatorItem autoenablesItems active loaded executing finished \
    cancelled ready concurrent asynchronous suspended valueWraps autorepeat pullsDown richText importsGraphics allowsUndo usesFontPanel usesRuler usesSingleLineMode wantsLayer boolValue floating \
    refusesFirstResponder expanded collapsed autosavesConfiguration allowsUserCustomization automaticallyAdjustsFontSizeToFitWidth selectsInsertedObjects avoidsEmptySelection preservesSelection \
    alwaysUsesMultipleValuesMarker automaticallyPreparesContent automaticallyRearrangesObjects clearsFilterPredicateOnInsertion detachesHiddenViews usesGroupingSeparator usesSignificantDigits alwaysShowsDecimalSeparator generatesDecimalNumbers allowsFloats lenient partialStringValidationEnabled doesRelativeDateFormatting \
    translatesAutoresizingMaskIntoConstraints";
const WHOLES: &str = "tag state integerValue intValue controlSize alignment lineBreakMode selectedRow selectedColumn numberOfRows numberOfColumns selectedIndex selectionIndex selectedSegment indexOfSelectedItem \
    selectedTag count length level style styleMask bezelStyle borderType boxType titlePosition imagePosition imageScaling imageAlignment numberOfTickMarks tickMarkPosition windowNumber maxConcurrentOperationCount \
    qualityOfService queuePriority statusCode numberOfItems keyEquivalentModifierMask autoresizingMask orientation distribution toolTipTag segmentCount hash selectionHighlightStyle maximumFractionDigits minimumFractionDigits maximumIntegerDigits minimumIntegerDigits maximumSignificantDigits minimumSignificantDigits groupingSize \
    secondaryGroupingSize formatWidth numberStyle roundingMode paddingPosition dateStyle timeStyle formatterBehavior completedUnitCount totalUnitCount";
const REALS: &str = "doubleValue minValue maxValue increment alphaValue pointSize rowHeight spacing borderWidth cornerRadius fontSize timeIntervalSinceReferenceDate timeIntervalSince1970 width minWidth maxWidth \
    backingScaleFactor priority constant multiplier fractionCompleted timeoutInterval altIncrementValue knobThickness magnification frameRotation baselineOffset lineSpacing";
const RECTS: &str = "frame bounds visibleRect documentRect documentVisibleRect contentLayoutRect visibleFrame";
const SIZES: &str = "size frameSize minSize maxSize contentMinSize contentMaxSize intrinsicContentSize contentSize fittingSize intercellSpacing cellSize";

fn known(key: &str) -> &'static [u8] {
    let has = |all: &str| all.split_whitespace().any(|k| k == key);
    if has(TRUTHS) {
        b"B"
    } else if has(WHOLES) {
        b"q"
    } else if has(REALS) {
        b"d"
    } else if key == "floatValue" {
        b"f"
    } else if has(RECTS) {
        b"{CGRect={CGPoint=dd}{CGSize=dd}}"
    } else if has(SIZES) {
        b"{CGSize=dd}"
    } else if key == "selectedRange" || key == "range" {
        b"{_NSRange=QQ}"
    } else {
        b"@"
    }
}
fn bare(kind: &[u8]) -> &[u8] {
    let n = kind.iter().take_while(|c| b"rnNoORVA".contains(c)).count();
    &kind[n..]
}
fn first(kind: &[u8]) -> u8 {
    bare(kind).first().copied().unwrap_or(b'v')
}
/// An object for a value of a type.
fn boxed(kind: &[u8], b: &[u8]) -> Id {
    let word = || {
        let mut w = [0u8; 8];
        let n = b.len().min(8);
        w[..n].copy_from_slice(&b[..n]);
        u64::from_le_bytes(w)
    };
    let number = |of: &str, v: u64| send(class("NSNumber"), of, &[v as usize]);
    match first(kind) {
        b'@' | b'#' => word() as Id,
        b'B' => number("numberWithBool:", (word() & 0xff != 0) as u64),
        // `BOOL` is a character on Intel; one that is neither yes nor no is a number.
        b'c' if word() & 0xff <= 1 => number("numberWithBool:", word() & 0xff),
        b'c' => number("numberWithInteger:", word() as u8 as i8 as i64 as u64),
        b'C' => number("numberWithInteger:", word() as u8 as u64),
        b's' => number("numberWithInteger:", word() as u16 as i16 as i64 as u64),
        b'S' => number("numberWithInteger:", word() as u16 as u64),
        b'i' | b'l' => number("numberWithInteger:", word() as u32 as i32 as i64 as u64),
        b'I' | b'L' => number("numberWithInteger:", word() as u32 as u64),
        b'q' => number("numberWithInteger:", word()),
        b'Q' => number("numberWithUnsignedInteger:", word()),
        b'f' => objc_autorelease(crate::collections::nsnumber_double(f32::from_bits(word() as u32) as f64)),
        b'd' => objc_autorelease(crate::collections::nsnumber_double(f64::from_bits(word()))),
        b'v' => NIL,
        _ => {
            let kind = std::ffi::CString::new(bare(kind)).unwrap_or_default();
            send(class("NSValue"), "valueWithBytes:objCType:", &[b.as_ptr() as usize, kind.as_ptr() as usize])
        }
    }
}
/// The bytes of a value of a type, from its object. `None` for nil where that is no value.
fn unboxed(kind: &[u8], v: Id) -> Option<Vec<u8>> {
    let kind = bare(kind);
    let c = first(kind);
    if matches!(c, b'@' | b'#') {
        return Some((v as u64).to_le_bytes().to_vec());
    }
    if v.is_null() {
        return None;
    }
    if matches!(c, b'{' | b'(' | b'^' | b'*' | b':' | b'[') {
        // Room for one of another size than it should be.
        let mut b = vec![0u8; size_of_type(kind).max(64)];
        send(v, "getValue:", &[b.as_mut_ptr() as usize]);
        b.truncate(size_of_type(kind));
        return Some(b);
    }
    let real = || if responds(v, "doubleValue") { asks_real(v, "doubleValue") } else { 0.0 };
    let whole = || if responds(v, "longLongValue") { send(v, "longLongValue", &[]) as i64 } else if responds(v, "integerValue") { send(v, "integerValue", &[]) as i64 } else { 0 };
    Some(match c {
        b'd' => real().to_le_bytes().to_vec(),
        b'f' => (real() as f32).to_le_bytes().to_vec(),
        b'B' => vec![(if responds(v, "boolValue") { asks(v, "boolValue", &[]) } else { whole() != 0 }) as u8],
        _ => whole().to_le_bytes()[..size_of_type(kind).min(8)].to_vec(),
    })
}

// ---------------------------------------------------------------- Finding things

fn capital(k: &str) -> String {
    let mut c = k.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}
struct Method {
    sel: Sel,
    imp: P,
    kind: Vec<u8>,
}
/// The types a method was made with; null if nobody said.
fn recorded(m: *const ObjcMethod) -> Sel {
    if m.is_null() { std::ptr::null() } else { recorded_type_encoding(m).unwrap_or(std::ptr::null()) }
}
fn method(o: Id, name: &str) -> Option<Method> {
    let (c, sel) = (object_getClass(o), intern_sel(name));
    let imp = class_getMethodImplementation(c, sel);
    if imp.is_null() {
        return None;
    }
    let types = recorded(class_getInstanceMethod(c, sel));
    // SAFETY: a method's types are a string that stays.
    let kind = if types.is_null() { Vec::new() } else { unsafe { CStr::from_ptr(types) }.to_bytes().to_vec() };
    Some(Method { sel, imp, kind })
}
/// The variable of an object with a name, or one of the names a property gives it: its place
/// and its type.
fn variable(o: Id, key: &str) -> Option<(*mut u8, Vec<u8>)> {
    let c = object_getClass(o);
    let direct = send(c as Id, "accessInstanceVariablesDirectly", &[]) as u8 != 0;
    if !direct {
        return None;
    }
    [format!("_{key}"), format!("_is{}", capital(key)), key.to_owned(), format!("is{}", capital(key))].iter().find_map(|n| {
        let v = class_getInstanceVariable(c, std::ffi::CString::new(n.as_str()).ok()?.as_ptr());
        let types = ivar_getTypeEncoding(v);
        if v.is_null() || types.is_null() {
            return None;
        }
        // SAFETY: the variable is in the object, at its offset.
        let kind = unsafe { CStr::from_ptr(types) }.to_bytes().to_vec();
        // One Swift made has no type: it is reached through its property only.
        (!kind.is_empty()).then(|| (unsafe { (o as *mut u8).offset(ivar_getOffset(v)) }, kind))
    })
}
fn ask(o: Id, m: &Method, key: &str) -> Id {
    let typed = !m.kind.is_empty();
    let kind = if typed { m.kind.clone() } else { [known(key), b"@:"].concat() };
    let b = call_typed(o, m.sel, m.imp, &kind, &[]);
    // A number of a property of ours that is not in the lists above.
    let odd = !typed && first(&kind) == b'@' && b.iter().any(|&b| b != 0) && object_getClass(u64::from_le_bytes(b[..8].try_into().unwrap()) as P).is_null();
    boxed(if odd { b"q" } else { &kind }, &b)
}

extern "C-unwind" fn value(o: Id, _: Sel, key: Id) -> Id {
    let Some(k) = string(key).filter(|k| !k.is_empty()) else {
        raise("NSInvalidArgumentException", "-[NSObject valueForKey:]: attempt to retrieve a value for a nil key");
        return NIL;
    };
    let up = capital(&k);
    for name in [format!("get{up}"), k.clone(), format!("is{up}"), format!("_get{up}"), format!("_{k}")] {
        if let Some(m) = method(o, &name) {
            return ask(o, &m, &k);
        }
    }
    // One that is only told by its count and what is at each place.
    if let (Some(count), true) = (method(o, &format!("countOf{up}")), responds(o, &format!("objectIn{up}AtIndex:"))) {
        let n = send(ask(o, &count, "count"), "integerValue", &[]) as usize;
        return array((0..n).map(|i| send(o, &format!("objectIn{up}AtIndex:"), &[i])).collect());
    }
    if let Some((at, kind)) = variable(o, &k) {
        // SAFETY: as many bytes as its type takes.
        let b = unsafe { std::slice::from_raw_parts(at, size_of_type(&kind)) };
        return boxed(&kind, b);
    }
    send(o, "valueForUndefinedKey:", &[key as usize])
}

extern "C-unwind" fn set_value(o: Id, _: Sel, v: Id, key: Id) {
    let Some(k) = string(key).filter(|k| !k.is_empty()) else {
        return raise("NSInvalidArgumentException", "-[NSObject setValue:forKey:]: attempt to set a value for a nil key");
    };
    let up = capital(&k);
    let nil = || {
        send(o, "setNilValueForKey:", &[key as usize]);
    };
    for name in [format!("set{up}:"), format!("_set{up}:"), format!("setIs{up}:")] {
        if let Some(m) = method(o, &name) {
            let kind = if m.kind.is_empty() { [b"v@:", known(&k)].concat() } else { m.kind.clone() };
            let of = crate::invocation::argument_type(&kind, 2);
            let Some(b) = unboxed(&of, v) else { return nil() };
            call_typed(o, m.sel, m.imp, &kind, &[b]);
            return;
        }
    }
    if let Some((at, kind)) = variable(o, &k) {
        let Some(b) = unboxed(&kind, v) else { return nil() };
        will(o, &k, SETTING, NIL);
        if first(&kind) == b'@' {
            obuntu_abi_objc::sync_eh::objc_storeStrong(at.cast(), v);
        } else {
            // SAFETY: as many bytes as its type takes.
            unsafe { std::ptr::copy_nonoverlapping(b.as_ptr(), at, b.len()) };
        }
        return did(o, &k, SETTING, NIL);
    }
    send(o, "setValue:forUndefinedKey:", &[v as usize, key as usize]);
}

/// Sets a value by name if the object has one of that name, and says whether it does.
pub fn set_if_known(o: Id, key: &str, v: Id) -> bool {
    let up = capital(key);
    let has = [format!("set{up}:"), format!("_set{up}:"), format!("setIs{up}:")].iter().any(|n| responds(o, n)) || variable(o, key).is_some();
    if has {
        set_value(o, std::ptr::null(), v, text(key));
    }
    has
}
/// Whether the class of an object is one of ours, whose properties may not all be here yet.
fn ours(o: Id) -> bool {
    obuntu_abi_objc::reflect::class_get_image_name(object_getClass(o)).is_null()
}
fn undefined(o: Id, key: Id, what: &str) {
    let of = string(send(o, "className", &[])).unwrap_or_default();
    let k = string(key).unwrap_or_default();
    raise("NSUnknownKeyException", &format!("[<{of} {o:p}> {what}]: this class is not key value coding-compliant for the key {k}."));
}
#[derive(Default)]
struct Extra(HashMap<String, Id>);
unsafe impl Send for Extra {}
impl Drop for Extra {
    fn drop(&mut self) {
        self.0.values().for_each(|&v| obuntu_abi_objc::dispatch::objc_release(v));
    }
}
/// A value under a name an object of our own does not know. An app's are mistakes.
extern "C-unwind" fn get_undefined(o: Id, _: Sel, key: Id) -> Id {
    if ours(o) {
        let k = string(key).unwrap_or_default();
        let known = crate::props::load(o, "undefinedKeys") != 0;
        return if known { with::<Extra, _>(crate::props::companion::<Extra>(o, "undefinedKeys"), |e| e.0.get(&k).copied()).unwrap_or(NIL) } else { NIL };
    }
    undefined(o, key, "valueForUndefinedKey:");
    NIL
}
extern "C-unwind" fn set_undefined(o: Id, _: Sel, v: Id, key: Id) {
    if !ours(o) {
        return undefined(o, key, "setValue:forUndefinedKey:");
    }
    let k = string(key).unwrap_or_default();
    will(o, &k, SETTING, NIL);
    let new = if v.is_null() { NIL } else { objc_retain(v) };
    let old = with::<Extra, _>(crate::props::companion::<Extra>(o, "undefinedKeys"), |e| if new.is_null() { e.0.remove(&k) } else { e.0.insert(k.clone(), new) });
    did(o, &k, SETTING, NIL);
    if let Some(old) = old {
        obuntu_abi_objc::dispatch::objc_release(old);
    }
}
extern "C-unwind" fn set_nil(o: Id, _: Sel, key: Id) {
    let of = string(send(o, "className", &[])).unwrap_or_default();
    raise("NSInvalidArgumentException", &format!("[<{of} {o:p}> setNilValueForKey]: could not set nil as the value for the key {}.", string(key).unwrap_or_default()));
}

extern "C-unwind" fn value_at_path(o: Id, _: Sel, path: Id) -> Id {
    let p = string(path).unwrap_or_default();
    match p.split_once('.') {
        None => send(o, "valueForKey:", &[path as usize]),
        Some((k, rest)) => {
            let next = send(o, "valueForKey:", &[text(k) as usize]);
            if next.is_null() { NIL } else { send(next, "valueForKeyPath:", &[text(rest) as usize]) }
        }
    }
}
extern "C-unwind" fn set_value_at_path(o: Id, _: Sel, v: Id, path: Id) {
    let p = string(path).unwrap_or_default();
    match p.split_once('.') {
        None => send(o, "setValue:forKey:", &[v as usize, path as usize]),
        Some((k, rest)) => {
            let next = send(o, "valueForKey:", &[text(k) as usize]);
            if next.is_null() { NIL } else { send(next, "setValue:forKeyPath:", &[v as usize, text(rest) as usize]) }
        }
    };
}
extern "C-unwind" fn validate(o: Id, _: Sel, place: *mut Id, key: Id, error: *mut Id) -> bool {
    let name = format!("validate{}:error:", capital(&string(key).unwrap_or_default()));
    !responds(o, &name) || asks(o, &name, &[place as usize, error as usize])
}
extern "C-unwind" fn validate_path(o: Id, _: Sel, place: *mut Id, path: Id, error: *mut Id) -> bool {
    let p = string(path).unwrap_or_default();
    match p.split_once('.') {
        None => asks(o, "validateValue:forKey:error:", &[place as usize, path as usize, error as usize]),
        Some((k, rest)) => {
            let next = send(o, "valueForKey:", &[text(k) as usize]);
            next.is_null() || asks(next, "validateValue:forKeyPath:error:", &[place as usize, text(rest) as usize, error as usize])
        }
    }
}
extern "C-unwind" fn yes(_: Id, _: Sel) -> bool {
    true
}
extern "C-unwind" fn values_for(this: Id, _: Sel, keys: Id) -> Id {
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    for k in list(keys) {
        let v = send(this, "valueForKey:", &[k as usize]);
        let v = if v.is_null() { send(class("NSNull"), "null", &[]) } else { v };
        send(d, "setObject:forKey:", &[v as usize, k as usize]);
    }
    d
}
extern "C-unwind" fn set_values(this: Id, _: Sel, values: Id) {
    for k in list(send(values, "allKeys", &[])) {
        let v = send(values, "objectForKey:", &[k as usize]);
        let v = if v == send(class("NSNull"), "null", &[]) { NIL } else { v };
        send(this, "setValue:forKey:", &[v as usize, k as usize]);
    }
}

// ---------------------------------------------------------------- Lists

fn null() -> Id {
    send(class("NSNull"), "null", &[])
}
/// What a list says for a key: what each of its items does.
extern "C-unwind" fn list_value(o: Id, s: Sel, key: Id) -> Id {
    let k = string(key).unwrap_or_default();
    if let Some(own) = k.strip_prefix('@') {
        return if own == "count" { boxed(b"Q", &(send(o, "count", &[]) as u64).to_le_bytes()) } else { value(o, s, text(own)) };
    }
    each(o, |i| send(i, "valueForKey:", &[key as usize]))
}
fn is_set(o: Id) -> bool {
    is_a(o, "NSSet") || is_a(o, "NSOrderedSet")
}
fn items(o: Id) -> Vec<Id> {
    if is_a(o, "NSOrderedSet") { list(send(o, "array", &[])) } else if is_a(o, "NSSet") { list(send(o, "allObjects", &[])) } else { list(o) }
}
fn each(o: Id, f: impl Fn(Id) -> Id) -> Id {
    let set = is_set(o);
    let all = array(items(o).into_iter().map(f).filter(|v| !set || !v.is_null()).map(|v| if v.is_null() { null() } else { v }).collect());
    if set { send(class("NSSet"), "setWithArray:", &[all as usize]) } else { all }
}
/// The same for a path, in which `@sum` and the like take all items together.
extern "C-unwind" fn list_path(o: Id, _: Sel, path: Id) -> Id {
    let p = string(path).unwrap_or_default();
    let (k, rest) = p.split_once('.').map_or((p.as_str(), None), |(k, r)| (k, Some(r)));
    if let Some(what) = k.strip_prefix('@') {
        if what == "count" {
            return list_value(o, std::ptr::null(), text(k));
        }
        let of = |i: Id| rest.map_or(i, |r| send(i, "valueForKeyPath:", &[text(r) as usize]));
        let all: Vec<Id> = items(o).into_iter().map(of).filter(|v| !v.is_null() && *v != null()).collect();
        let sum = || all.iter().map(|&v| asks_real(v, "doubleValue")).sum::<f64>();
        let number = |v: f64| objc_autorelease(crate::collections::nsnumber_double(v));
        let best = |want: isize| all.iter().copied().reduce(|a, b| if send(b, "compare:", &[a as usize]) as isize == want { b } else { a }).unwrap_or(NIL);
        let distinct = |v: Id| send(send(class("NSOrderedSet"), "orderedSetWithArray:", &[v as usize]), "array", &[]);
        let flat = || array(all.iter().flat_map(|&v| items(v)).collect());
        return match what {
            "sum" => number(sum()),
            "avg" => number(if all.is_empty() { 0.0 } else { sum() / all.len() as f64 }),
            "max" => best(1),
            "min" => best(-1),
            "unionOfObjects" => array(all),
            "distinctUnionOfObjects" => distinct(array(all)),
            "unionOfArrays" => flat(),
            "distinctUnionOfArrays" => distinct(flat()),
            "distinctUnionOfSets" => send(class("NSSet"), "setWithArray:", &[flat() as usize]),
            _ => {
                undefined(o, text(k), "valueForKeyPath:");
                NIL
            }
        };
    }
    match rest {
        None => send(o, "valueForKey:", &[path as usize]),
        // Asked of every item with the whole path, for an operator further along it.
        Some(_) if !p.contains('@') => each(o, |i| send(i, "valueForKeyPath:", &[path as usize])),
        Some(r) => send(send(o, "valueForKey:", &[text(k) as usize]), "valueForKeyPath:", &[text(r) as usize]),
    }
}
extern "C-unwind" fn list_set_value(o: Id, _: Sel, v: Id, key: Id) {
    for i in items(o) {
        send(i, "setValue:forKey:", &[v as usize, key as usize]);
    }
}

// ---------------------------------------------------------------- Lists of an object, to change

/// What stands for a list of an object: changing it changes the object's.
#[derive(Default)]
struct Proxy {
    owner: Option<Held>,
    key: String,
}
extern "C-unwind" fn mutable_list(o: Id, _: Sel, key: Id) -> Id {
    let p = make(class("_NSKeyValueMutableArray"), Proxy { owner: Some(Held::new(o)), key: string(key).unwrap_or_default() });
    p
}
extern "C-unwind" fn mutable_list_at(o: Id, _: Sel, path: Id) -> Id {
    let p = string(path).unwrap_or_default();
    match p.rsplit_once('.') {
        None => send(o, "mutableArrayValueForKey:", &[path as usize]),
        Some((to, k)) => send(send(o, "valueForKeyPath:", &[text(to) as usize]), "mutableArrayValueForKey:", &[text(k) as usize]),
    }
}
fn behind(p: Id) -> (Id, String) {
    with::<Proxy, _>(p, |p| (p.owner.as_ref().map_or(NIL, Held::get), p.key.clone()))
}
fn now(p: Id) -> Id {
    let (o, k) = behind(p);
    send(o, "valueForKey:", &[text(&k) as usize])
}
extern "C-unwind" fn proxy_count(p: Id, _: Sel) -> usize {
    let n = now(p);
    if n.is_null() { 0 } else { send(n, "count", &[]) as usize }
}
extern "C-unwind" fn proxy_at(p: Id, _: Sel, i: usize) -> Id {
    send(now(p), "objectAtIndex:", &[i])
}
fn indexes(i: usize) -> Id {
    send(class("NSIndexSet"), "indexSetWithIndex:", &[i])
}
/// Changes the list, through the object's own methods for that if it has them.
fn change(p: Id, kind: i64, i: usize, new: Id) {
    let (o, k) = behind(p);
    let up = capital(&k);
    let put = format!("insertObject:in{up}AtIndex:");
    let take = format!("removeObjectFrom{up}AtIndex:");
    if responds(o, &put) && responds(o, &take) {
        // They tell of it themselves.
        if kind != INSERTION {
            send(o, &take, &[i]);
        }
        if kind != REMOVAL {
            send(o, &put, &[new as usize, i]);
        }
        return;
    }
    let had = now(p);
    let changed = if had.is_null() { send(class("NSMutableArray"), "array", &[]) } else { objc_autorelease(send(had, "mutableCopy", &[])) };
    match kind {
        INSERTION => send(changed, "insertObject:atIndex:", &[new as usize, i]),
        REMOVAL => send(changed, "removeObjectAtIndex:", &[i]),
        _ => send(changed, "replaceObjectAtIndex:withObject:", &[i, new as usize]),
    };
    let own = responds(o, &format!("set{up}:")) || responds(o, &format!("_set{up}:"));
    let which = indexes(i);
    if own {
        // The setter would tell of a new list, not of what is new in it.
        will(o, &k, kind, which);
        quietly(o, &k, || {
            send(o, "setValue:forKey:", &[changed as usize, text(&k) as usize]);
        });
        return did(o, &k, kind, which);
    }
    match variable(o, &k) {
        Some((at, t)) if first(&t) == b'@' => {
            will(o, &k, kind, which);
            obuntu_abi_objc::sync_eh::objc_storeStrong(at.cast(), changed);
            did(o, &k, kind, which);
        }
        _ => {
            send(o, "setValue:forKey:", &[changed as usize, text(&k) as usize]);
        }
    }
}
extern "C-unwind" fn proxy_insert(p: Id, _: Sel, new: Id, i: usize) {
    change(p, INSERTION, i, new);
}
extern "C-unwind" fn proxy_remove(p: Id, _: Sel, i: usize) {
    change(p, REMOVAL, i, NIL);
}
extern "C-unwind" fn proxy_replace(p: Id, _: Sel, i: usize, new: Id) {
    change(p, REPLACEMENT, i, new);
}
extern "C-unwind" fn proxy_add(p: Id, s: Sel, new: Id) {
    change(p, INSERTION, proxy_count(p, s), new);
}
extern "C-unwind" fn proxy_remove_last(p: Id, s: Sel) {
    if let Some(i) = proxy_count(p, s).checked_sub(1) {
        change(p, REMOVAL, i, NIL);
    }
}
/// Every other change is a new list.
fn whole(p: Id, f: impl FnOnce(Id)) {
    let (o, k) = behind(p);
    let had = now(p);
    let changed = if had.is_null() { send(class("NSMutableArray"), "array", &[]) } else { objc_autorelease(send(had, "mutableCopy", &[])) };
    f(changed);
    send(o, "setValue:forKey:", &[changed as usize, text(&k) as usize]);
}
fn register_proxy() {
    let c = define::<Proxy>("_NSKeyValueMutableArray", "NSMutableArray");
    methods(c, &[
        ("count", proxy_count as P),
        ("objectAtIndex:", proxy_at as P),
        ("objectAtIndexedSubscript:", proxy_at as P),
        ("insertObject:atIndex:", proxy_insert as P),
        ("removeObjectAtIndex:", proxy_remove as P),
        ("replaceObjectAtIndex:withObject:", proxy_replace as P),
        ("addObject:", proxy_add as P),
        ("removeLastObject", proxy_remove_last as P),
    ]);
    macro_rules! whole_list {
        ($($sel:literal),*) => {$({
            extern "C-unwind" fn f(p: Id, _: Sel, a: usize, b: usize, c: usize) {
                whole(p, |l| {
                    send(l, $sel, &[a, b, c]);
                });
            }
            methods(c, &[($sel, f as P)]);
        })*};
    }
    whole_list!(
        "removeAllObjects", "removeObject:", "removeObjectIdenticalTo:", "removeObjectsInArray:", "addObjectsFromArray:", "setArray:", "exchangeObjectAtIndex:withObjectAtIndex:",
        "removeObjectsAtIndexes:", "insertObjects:atIndexes:", "replaceObjectsAtIndexes:withObjects:", "sortUsingDescriptors:", "sortUsingSelector:", "sortUsingComparator:",
        "removeObjectsInRange:", "filterUsingPredicate:", "setObject:atIndexedSubscript:", "sortUsingFunction:context:"
    );
}

// ---------------------------------------------------------------- Observing

const SETTING: i64 = 1;
const INSERTION: i64 = 2;
const REMOVAL: i64 = 3;
const REPLACEMENT: i64 = 4;
const NEW: usize = 1;
const OLD: usize = 2;
const INITIAL: usize = 4;
const PRIOR: usize = 8;

struct Watch {
    root: usize,
    observer: usize,
    path: String,
    options: usize,
    context: usize,
    /// Every object and key a change of which changes the value at the path.
    links: Vec<(usize, String)>,
}
#[derive(Default)]
struct Watches {
    next: u64,
    all: HashMap<u64, Watch>,
    by_key: HashMap<(usize, String), Vec<u64>>,
    /// Keys whose setters are not to say anything for now, by thread.
    quiet: Vec<(std::thread::ThreadId, usize, String)>,
    /// Setters that tell: by the number each was given.
    setters: Vec<Setter>,
    wrapped: HashSet<(usize, usize)>,
}
#[derive(Clone)]
struct Setter {
    was: usize,
    key: String,
    kind: Vec<u8>,
    change: i64,
}
impl Watches {
    fn unlink(&mut self, id: u64) -> Vec<(usize, String)> {
        let links = self.all.get_mut(&id).map(|w| std::mem::take(&mut w.links)).unwrap_or_default();
        for l in &links {
            if let Some(v) = self.by_key.get_mut(l) {
                v.retain(|&i| i != id);
                if v.is_empty() {
                    self.by_key.remove(l);
                }
            }
        }
        links
    }
    fn link(&mut self, id: u64, links: Vec<(usize, String)>) {
        // Never back to nothing: it only spares those that observe nothing.
        WATCHED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(w) = self.all.get_mut(&id) else { return };
        for l in &links {
            self.by_key.entry(l.clone()).or_default().push(id);
        }
        w.links = links;
    }
}
static WATCHES: Mutex<Option<Watches>> = Mutex::new(None);
struct Guard(MutexGuard<'static, Option<Watches>>);
impl std::ops::Deref for Guard {
    type Target = Watches;
    fn deref(&self) -> &Watches {
        self.0.as_ref().unwrap()
    }
}
impl std::ops::DerefMut for Guard {
    fn deref_mut(&mut self) -> &mut Watches {
        self.0.as_mut().unwrap()
    }
}
fn watches() -> Guard {
    let mut g = WATCHES.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_default();
    Guard(g)
}
#[cfg(test)]
pub(crate) fn observer_count(target: *const c_void) -> usize {
    watches().all.values().filter(|w| w.root == target as usize).count()
}

/// Is dropped with the object it hangs on, and with it what is known about that.
#[derive(Default)]
struct Gone(usize);
impl Drop for Gone {
    fn drop(&mut self) {
        let mut g = watches();
        let ids: Vec<u64> = g.all.iter().filter(|(_, w)| w.root == self.0 || w.observer == self.0).map(|(&i, _)| i).collect();
        for i in ids {
            g.unlink(i);
            g.all.remove(&i);
        }
        let left: Vec<_> = g.by_key.keys().filter(|k| k.0 == self.0).cloned().collect();
        for k in left {
            g.by_key.remove(&k);
        }
    }
}
fn note_end(o: Id) {
    use obuntu_abi_objc::assoc::{objc_getAssociatedObject, objc_setAssociatedObject, OBJC_ASSOCIATION_RETAIN};
    static KEY: u8 = 0;
    let key = &raw const KEY as *const c_void;
    if objc_getAssociatedObject(o, key).is_null() {
        pooled(|| objc_setAssociatedObject(o, key, make(define::<Gone>("_NSKeyValueObservance", "NSObject"), Gone(o as usize)), OBJC_ASSOCIATION_RETAIN));
    }
}

/// The paths of an object the value of a key is made from.
fn made_from(o: Id, key: &str) -> Vec<String> {
    let c = object_getClass(o) as Id;
    items(send(c, "keyPathsForValuesAffectingValueForKey:", &[text(key) as usize])).into_iter().filter_map(string).collect()
}
extern "C-unwind" fn affecting(c: Id, _: Sel, key: Id) -> Id {
    let name = format!("keyPathsForValuesAffecting{}", capital(&string(key).unwrap_or_default()));
    let found = if responds(c, &name) { send(c, &name, &[]) } else { NIL };
    if found.is_null() { send(class("NSSet"), "set", &[]) } else { found }
}
extern "C-unwind" fn tells(c: Id, _: Sel, key: Id) -> bool {
    let name = format!("automaticallyNotifiesObserversOf{}", capital(&string(key).unwrap_or_default()));
    !responds(c, &name) || asks(c, &name, &[])
}
fn links_of(o: Id, path: &str, into: &mut Vec<(usize, String)>) {
    if o.is_null() || !is_objc_object(o) {
        return;
    }
    // One that stands for others changes when they do.
    if responds(o, "obuntuStandsFor") {
        into.push((o as usize, path.to_owned()));
        for one in list(send(o, "obuntuStandsFor", &[])) {
            links_of(one, path, into);
        }
        return;
    }
    let (k, rest) = path.split_once('.').map_or((path, None), |(k, r)| (k, Some(r)));
    // Of all the items of a list, in its order: not of one of them.
    if k.starts_with('@') || into.contains(&(o as usize, k.to_owned())) && rest.is_none() {
        return;
    }
    into.push((o as usize, k.to_owned()));
    for p in made_from(o, k) {
        links_of(o, &p, into);
    }
    wrap(o, k);
    if let Some(rest) = rest {
        let next = send(o, "valueForKey:", &[text(k) as usize]);
        // A controller's objects are each looked at; other lists are not.
        if is_a(next, "NSArray") && is_a(o, "NSController") {
            let each = if let Some((op, r)) = rest.split_once('.') { if op.starts_with('@') { r } else { rest } } else { rest };
            list(next).into_iter().for_each(|i| links_of(i, each, into));
        } else if !next.is_null() && !is_a(next, "NSArray") && !is_a(next, "NSSet") {
            links_of(next, rest, into);
        }
    }
}
fn relink(id: u64) {
    let Some((root, path)) = watches().all.get(&id).map(|w| (w.root, w.path.clone())) else { return };
    let mut links = Vec::new();
    links_of(root as Id, &path, &mut links);
    let mut g = watches();
    g.unlink(id);
    g.link(id, links);
}

extern "C-unwind" fn observe(o: Id, _: Sel, observer: Id, path: Id, options: usize, context: usize) {
    let Some(p) = string(path).filter(|_| !observer.is_null()) else { return };
    let id = {
        let mut g = watches();
        g.next += 1;
        let id = g.next;
        g.all.insert(id, Watch { root: o as usize, observer: observer as usize, path: p, options, context, links: Vec::new() });
        id
    };
    note_end(o);
    note_end(observer);
    pooled(|| relink(id));
    if options & INITIAL != 0 {
        tell(id, SETTING, None, NIL, false);
    }
}
fn stop(o: Id, observer: Id, path: Id, context: Option<usize>) {
    let p = string(path).unwrap_or_default();
    let mut g = watches();
    // The one that was added last.
    let id = g.all.iter().filter(|(_, w)| w.root == o as usize && w.observer == observer as usize && w.path == p && context.is_none_or(|c| c == w.context)).map(|(&i, _)| i).max();
    let Some(id) = id else {
        drop(g);
        if ours(o) {
            return;
        }
        let of = string(send(o, "className", &[])).unwrap_or_default();
        return raise("NSRangeException", &format!("Cannot remove an observer <{observer:p}> for the key path \"{p}\" from <{of} {o:p}> because it is not registered as an observer."));
    };
    g.unlink(id);
    g.all.remove(&id);
}
/// How many paths are watched at all; most programs' dictionaries never are.
static WATCHED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// The key as text, if anyone watches it on an object.
pub(crate) fn watched_key(o: Id, key: Id) -> Option<String> {
    if WATCHED.load(std::sync::atomic::Ordering::Relaxed) == 0 {
        return None;
    }
    let k = string(key)?;
    watches().by_key.contains_key(&(o as usize, k.clone())).then_some(k)
}
/// Whether an observer still watches a path of an object.
pub fn is_observed(o: Id, observer: Id, path: &str) -> bool {
    watches().all.values().any(|w| w.root == o as usize && w.observer == observer as usize && w.path == path)
}
/// Tells observers of a key that is about to change.
pub fn changes(o: Id, key: &str) {
    will(o, key, SETTING, NIL);
}
pub fn changed(o: Id, key: &str) {
    did(o, key, SETTING, NIL);
}
extern "C-unwind" fn unobserve(o: Id, _: Sel, observer: Id, path: Id) {
    stop(o, observer, path, None);
}
extern "C-unwind" fn unobserve_with(o: Id, _: Sel, observer: Id, path: Id, context: usize) {
    stop(o, observer, path, Some(context));
}

/// Tells one observer.
fn tell(id: u64, kind: i64, old: Option<Id>, which: Id, prior: bool) {
    let Some((root, observer, path, options, context)) = watches().all.get(&id).map(|w| (w.root as Id, w.observer as Id, w.path.clone(), w.options, w.context)) else { return };
    if !is_objc_object(observer) || !is_objc_object(root) {
        return;
    }
    let change = send(class("NSMutableDictionary"), "dictionary", &[]);
    let put = |k: &str, v: Id| {
        send(change, "setObject:forKey:", &[if v.is_null() { null() } else { v } as usize, text(k) as usize]);
    };
    put("kind", boxed(b"q", &kind.to_le_bytes()));
    if prior {
        put("notificationIsPrior", boxed(b"B", &[1]));
    }
    // Of a list that something was put in or taken from, only that.
    let part = |all: Id| if which.is_null() || !is_a(all, "NSArray") { all } else { send(all, "objectsAtIndexes:", &[which as usize]) };
    if !which.is_null() {
        put("indexes", which);
    }
    if let Some(old) = old.filter(|_| options & OLD != 0 && kind != INSERTION) {
        put("old", old);
    }
    if options & NEW != 0 && !prior && kind != REMOVAL {
        put("new", part(send(root, "valueForKeyPath:", &[text(&path) as usize])));
    }
    if responds(observer, "observeValueForKeyPath:ofObject:change:context:") {
        send(observer, "observeValueForKeyPath:ofObject:change:context:", &[text(&path) as usize, root as usize, change as usize, context]);
    }
}
extern "C-unwind" fn not_expected(o: Id, _: Sel, path: Id, of: Id, _change: Id, _context: usize) {
    let (p, c) = (string(path).unwrap_or_default(), string(send(o, "className", &[])).unwrap_or_default());
    raise("NSInternalInconsistencyException", &format!("<{c} {o:p}>: An -observeValueForKeyPath:ofObject:change:context: message was received but not handled.\nKey path: {p}\nObserved object: {of:p}"));
}

/// A change under way: whom to tell, with what there was before.
struct Pending {
    object: usize,
    key: String,
    told: Vec<(u64, Option<Held>)>,
}
thread_local!(static PENDING: std::cell::RefCell<Vec<Pending>> = const { std::cell::RefCell::new(Vec::new()) });

fn observers_of(o: Id, key: &str) -> Vec<u64> {
    let g = watches();
    let quiet = !g.quiet.is_empty() && g.quiet.iter().any(|q| q.1 == o as usize && q.2 == key && q.0 == std::thread::current().id());
    if quiet { Vec::new() } else { g.by_key.get(&(o as usize, key.to_owned())).cloned().unwrap_or_default() }
}
/// The value of a key of an object is about to change.
pub(crate) fn will(o: Id, key: &str, kind: i64, which: Id) {
    let ids = observers_of(o, key);
    if ids.is_empty() {
        return;
    }
    pooled(|| {
        let mut told = Vec::new();
        for id in ids {
            let Some((root, path, options)) = watches().all.get(&id).map(|w| (w.root as Id, w.path.clone(), w.options)) else { continue };
            let old = (options & OLD != 0).then(|| {
                let all = send(root, "valueForKeyPath:", &[text(&path) as usize]);
                if which.is_null() || kind == INSERTION || !is_a(all, "NSArray") { all } else { send(all, "objectsAtIndexes:", &[which as usize]) }
            });
            if options & PRIOR != 0 {
                tell(id, kind, old, which, true);
            }
            told.push((id, old.map(Held::new)));
        }
        PENDING.with_borrow_mut(|p| p.push(Pending { object: o as usize, key: key.to_owned(), told }));
    });
}
/// It did.
pub(crate) fn did(o: Id, key: &str, kind: i64, which: Id) {
    let begun = PENDING.with_borrow_mut(|p| p.iter().rposition(|x| x.object == o as usize && x.key == key).map(|i| p.remove(i)));
    let told = match begun {
        Some(b) => b.told,
        // One that was only told of afterwards.
        None => observers_of(o, key).into_iter().map(|id| (id, None)).collect(),
    };
    pooled(|| {
        for (id, old) in &told {
            // What is at the end of its path may be another object's now.
            if watches().all.get(id).is_some_and(|w| w.links.len() > 1) {
                relink(*id);
            }
            tell(*id, kind, old.as_ref().map(|o| o.get()), which, false);
        }
    });
}
fn quietly(o: Id, key: &str, f: impl FnOnce()) {
    let entry = (std::thread::current().id(), o as usize, key.to_owned());
    watches().quiet.push(entry.clone());
    f();
    let mut g = watches();
    if let Some(i) = g.quiet.iter().rposition(|q| *q == entry) {
        g.quiet.remove(i);
    }
}
extern "C-unwind" fn will_change(o: Id, _: Sel, key: Id) {
    will(o, &string(key).unwrap_or_default(), SETTING, NIL);
}
extern "C-unwind" fn did_change(o: Id, _: Sel, key: Id) {
    did(o, &string(key).unwrap_or_default(), SETTING, NIL);
}
extern "C-unwind" fn will_change_at(o: Id, _: Sel, kind: i64, which: Id, key: Id) {
    will(o, &string(key).unwrap_or_default(), kind, which);
}
extern "C-unwind" fn did_change_at(o: Id, _: Sel, kind: i64, which: Id, key: Id) {
    did(o, &string(key).unwrap_or_default(), kind, which);
}
/// Sets of an object: told of as new ones.
extern "C-unwind" fn will_change_set(o: Id, s: Sel, key: Id, _kind: usize, _with: Id) {
    will_change(o, s, key);
}
extern "C-unwind" fn did_change_set(o: Id, s: Sel, key: Id, _kind: usize, _with: Id) {
    did_change(o, s, key);
}

// ---------------------------------------------------------------- Setters that tell

/// Puts the methods that change a key of an object behind code that tells of it.
fn wrap(o: Id, key: &str) {
    let c = object_getClass(o);
    if !asks(c as Id, "automaticallyNotifiesObserversForKey:", &[text(key) as usize]) {
        return;
    }
    let up = capital(key);
    for (name, change) in [(format!("set{up}:"), SETTING), (format!("_set{up}:"), SETTING), (format!("insertObject:in{up}AtIndex:"), INSERTION), (format!("removeObjectFrom{up}AtIndex:"), REMOVAL)] {
        let sel = intern_sel(&name);
        let m = class_getInstanceMethod(c, sel);
        if m.is_null() {
            continue;
        }
        // SAFETY: the runtime's own record of the method.
        let owner = unsafe { (*m).cls } as usize;
        // What an object of ours takes for more than that is told of where it changes.
        if owner == class("NSObject") as usize {
            continue;
        }
        let mut g = watches();
        if !g.wrapped.insert((owner, sel as usize)) {
            continue;
        }
        let types = recorded(m);
        let kind = if types.is_null() { [b"v@:", known(key)].concat() } else { unsafe { CStr::from_ptr(types) }.to_bytes().to_vec() };
        let n = g.setters.len();
        g.setters.push(Setter { was: method_getImplementation(m) as usize, key: key.to_owned(), kind, change });
        method_setImplementation(m, teller(n) as P);
    }
}
/// Code that goes on in `told_setter` with a number for its fifth argument, which no setter
/// has one of its own for. A page of it is written at a time, and never after it can run.
fn teller(n: usize) -> usize {
    const SIZE: usize = 32;
    const PAGE: usize = 4096;
    static PAGES: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    unsafe extern "C" {
        fn mmap(at: *mut c_void, len: usize, protection: i32, flags: i32, fd: i32, offset: i64) -> *mut c_void;
        fn mprotect(at: *mut c_void, len: usize, protection: i32) -> i32;
    }
    const READ: i32 = 1;
    const WRITE: i32 = 2;
    const RUN: i32 = 4;
    const PRIVATE_MEMORY: i32 = 0x22;
    let mut pages = PAGES.lock().unwrap_or_else(|e| e.into_inner());
    while pages.len() <= n / (PAGE / SIZE) {
        let from = pages.len() * (PAGE / SIZE);
        let code: Vec<u8> = (from..from + PAGE / SIZE)
            .flat_map(|n| {
                let mut c = vec![0x49, 0xb8]; // mov r8, n
                c.extend((n as u64).to_le_bytes());
                c.extend([0x48, 0xb8]); // mov rax, told_setter
                c.extend((told_setter as *const () as u64).to_le_bytes());
                c.extend([0xff, 0xe0]); // jmp rax
                c.resize(SIZE, 0xcc);
                c
            })
            .collect();
        // SAFETY: a new page of its own.
        pages.push(unsafe {
            let page = mmap(std::ptr::null_mut(), PAGE, READ | WRITE, PRIVATE_MEMORY, -1, 0);
            assert!(page as isize != -1, "no memory for setters");
            std::ptr::copy_nonoverlapping(code.as_ptr(), page.cast(), PAGE);
            assert_eq!(mprotect(page, PAGE, READ | RUN), 0);
            page as usize
        });
    }
    pages[n / (PAGE / SIZE)] + n % (PAGE / SIZE) * SIZE
}
type Set = extern "C-unwind" fn(Id, Sel, u64, u64, usize, usize, f64, f64, f64, f64, GuestRect) -> u64;
/// Every way a value can arrive at once: in one or two registers of either kind, or on the
/// stack. All are handed on as they came.
#[allow(clippy::too_many_arguments)]
extern "C-unwind" fn told_setter(o: Id, sel: Sel, a: u64, b: u64, n: usize, _: usize, x: f64, y: f64, z: f64, t: f64, r: GuestRect) -> u64 {
    // Code of another processor's has a rectangle in four registers, not on the stack.
    let r = if guest_imps_are_hooked() && obuntu_abi_objc::dispatch::msg_from_app() { GuestRect { x, y, w: z, h: t } } else { r };
    let s = {
        let g = watches();
        g.setters[n].clone()
    };
    let go = || {
        if !guest_imps_are_hooked() {
            // SAFETY: the method this code took the place of.
            return unsafe { std::mem::transmute::<usize, Set>(s.was) }(o, sel, a, b, 0, 0, x, y, z, t, r);
        }
        let of = crate::invocation::argument_type(&s.kind, 2);
        let words: Vec<u64> = match (first(&of), size_of_type(&of)) {
            (b'f' | b'd', _) => vec![x.to_bits()],
            (b'{', 32) => vec![r.x.to_bits(), r.y.to_bits(), r.w.to_bits(), r.h.to_bits()],
            (b'{', _) if of.ends_with(b"dd}") => vec![x.to_bits(), y.to_bits()],
            _ => vec![a, b],
        };
        let mut args = vec![words.iter().flat_map(|w| w.to_le_bytes()).take(size_of_type(&of)).collect::<Vec<u8>>()];
        if s.change == INSERTION {
            args.push(b.to_le_bytes().to_vec());
        }
        call_typed(o, sel, s.was as P, &s.kind, &args);
        0
    };
    if observers_of(o, &s.key).is_empty() {
        return go();
    }
    let which = match s.change {
        INSERTION => indexes(b as usize),
        REMOVAL => indexes(a as usize),
        _ => NIL,
    };
    will(o, &s.key, s.change, which);
    let r = go();
    did(o, &s.key, s.change, which);
    r
}

extern "C-unwind" fn information(o: Id, _: Sel) -> usize {
    crate::props::load(o, "observationInfo") as usize
}
extern "C-unwind" fn set_information(o: Id, _: Sel, v: usize) {
    crate::props::store(o, "observationInfo", crate::props::Kind::Int, v as u64);
}

pub(crate) fn register() {
    let object = class("NSObject");
    methods(object, &[
        ("valueForKey:", value as P),
        ("setValue:forKey:", set_value as P),
        ("valueForKeyPath:", value_at_path as P),
        ("setValue:forKeyPath:", set_value_at_path as P),
        ("valueForUndefinedKey:", get_undefined as P),
        ("setValue:forUndefinedKey:", set_undefined as P),
        ("setNilValueForKey:", set_nil as P),
        ("validateValue:forKey:error:", validate as P),
        ("validateValue:forKeyPath:error:", validate_path as P),
        ("dictionaryWithValuesForKeys:", values_for as P),
        ("setValuesForKeysWithDictionary:", set_values as P),
        ("mutableArrayValueForKey:", mutable_list as P),
        ("mutableArrayValueForKeyPath:", mutable_list_at as P),
        ("addObserver:forKeyPath:options:context:", observe as P),
        ("removeObserver:forKeyPath:", unobserve as P),
        ("removeObserver:forKeyPath:context:", unobserve_with as P),
        ("observeValueForKeyPath:ofObject:change:context:", not_expected as P),
        ("willChangeValueForKey:", will_change as P),
        ("didChangeValueForKey:", did_change as P),
        ("willChange:valuesAtIndexes:forKey:", will_change_at as P),
        ("didChange:valuesAtIndexes:forKey:", did_change_at as P),
        ("willChangeValueForKey:withSetMutation:usingObjects:", will_change_set as P),
        ("didChangeValueForKey:withSetMutation:usingObjects:", did_change_set as P),
        ("observationInfo", information as P),
        ("setObservationInfo:", set_information as P),
    ]);
    class_methods(object, &[
        ("accessInstanceVariablesDirectly", yes as P),
        ("keyPathsForValuesAffectingValueForKey:", affecting as P),
        ("automaticallyNotifiesObserversForKey:", tells as P),
    ]);
    for l in ["NSArray", "NSSet", "NSOrderedSet"] {
        methods(class(l), &[("valueForKey:", list_value as P), ("valueForKeyPath:", list_path as P), ("setValue:forKey:", list_set_value as P)]);
    }
    register_proxy();
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_objc::runtime::{class_addMethod, objc_alloc_init, objc_allocateClassPair, objc_registerClassPair};
    use obuntu_abi_objc::ivar::class_addIvar;

    static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static AREA: Mutex<GuestRect> = Mutex::new(GuestRect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 });
    static WIDTH: Mutex<f64> = Mutex::new(1.5);
    extern "C-unwind" fn seen(_: Id, _: Sel, path: Id, _of: Id, change: Id, _: usize) {
        let of = |k: &str| {
            let v = send(change, "objectForKey:", &[text(k) as usize]);
            if v.is_null() { "-".into() } else { string(send(v, "description", &[])).unwrap_or_default() }
        };
        SEEN.lock().unwrap().push(format!("{} {} {} {}", string(path).unwrap(), of("kind"), of("old"), of("new")));
    }
    extern "C-unwind" fn width(_: Id, _: Sel) -> f64 {
        *WIDTH.lock().unwrap()
    }
    extern "C-unwind" fn set_width(_: Id, _: Sel, w: f64) {
        *WIDTH.lock().unwrap() = w;
    }
    extern "C-unwind" fn area(_: Id, _: Sel) -> GuestRect {
        *AREA.lock().unwrap()
    }
    extern "C-unwind" fn set_area(_: Id, _: Sel, r: GuestRect) {
        *AREA.lock().unwrap() = r;
    }
    extern "C-unwind" fn doubled(o: Id, _: Sel) -> f64 {
        width(o, std::ptr::null()) * 2.0
    }
    extern "C-unwind" fn doubled_from(_: Id, _: Sel) -> Id {
        send(class("NSSet"), "setWithObject:", &[text("width") as usize])
    }
    fn said() -> Vec<String> {
        std::mem::take(&mut SEEN.lock().unwrap())
    }

    use obuntu_abi_objc::runtime::ObjcClass;

    #[test]
    fn values_are_found_by_name_and_setters_tell_of_them() {
        crate::init_foundation_classes();
        let c = objc_allocateClassPair(class("NSObject") as *const ObjcClass, c"KvcTestThing".as_ptr(), 0);
        let add = |s: &str, f: P, t: &CStr| class_addMethod(c, intern_sel(s), f, t.as_ptr());
        class_addIvar(c, c"_count".as_ptr(), 4, 2, c"i".as_ptr());
        class_addIvar(c, c"_names".as_ptr(), 8, 3, c"@".as_ptr());
        class_addIvar(c, c"_next".as_ptr(), 8, 3, c"@".as_ptr());
        add("width", width as P, c"d16@0:8");
        add("setWidth:", set_width as P, c"v24@0:8d16");
        add("area", area as P, c"{CGRect={CGPoint=dd}{CGSize=dd}}16@0:8");
        add("setArea:", set_area as P, c"v48@0:8{CGRect={CGPoint=dd}{CGSize=dd}}16");
        add("doubled", doubled as P, c"d16@0:8");
        class_addMethod(unsafe { (*c).isa } as *mut ObjcClass, intern_sel("keyPathsForValuesAffectingDoubled"), doubled_from as P, c"@16@0:8".as_ptr());
        add("observeValueForKeyPath:ofObject:change:context:", seen as P, c"v48@0:8@16@24@32^v40");
        objc_registerClassPair(c);
        let (o, eye) = (objc_alloc_init(c), objc_alloc_init(c));
        let get = |k: &str| send(o, "valueForKeyPath:", &[text(k) as usize]);
        let set = |k: &str, v: Id| send(o, "setValue:forKeyPath:", &[v as usize, text(k) as usize]);
        let int = |n: i64| boxed(b"q", &n.to_le_bytes());
        let watch = |k: &str, options: usize| send(o, "addObserver:forKeyPath:options:context:", &[eye as usize, text(k) as usize, options, 0]);
        let unwatch = |k: &str| send(o, "removeObserver:forKeyPath:", &[eye as usize, text(k) as usize]);

        set("count", int(-7));
        assert_eq!(send(get("count"), "integerValue", &[]) as i64, -7);
        assert_eq!(asks_real(get("width"), "doubleValue"), 1.5);
        let r = [1.0f64, 2.0, 3.0, 4.0];
        let v = send(class("NSValue"), "valueWithBytes:objCType:", &[r.as_ptr() as usize, c"{CGRect={CGPoint=dd}{CGSize=dd}}".as_ptr() as usize]);
        watch("area", 0);
        set("area", v);
        assert_eq!(*AREA.lock().unwrap(), GuestRect { x: 1.0, y: 2.0, w: 3.0, h: 4.0 });
        assert_eq!(said(), ["area 1 - -"]);
        unwatch("area");

        // The setter called as the app calls it, not by name.
        watch("width", NEW | OLD | INITIAL);
        watch("doubled", NEW);
        let m = method(o, "setWidth:").unwrap();
        type SetReal = extern "C-unwind" fn(Id, Sel, f64);
        let setter = unsafe { std::mem::transmute::<P, SetReal>(m.imp) };
        setter(o, m.sel, 4.0);
        let mut got = said();
        got.sort();
        assert_eq!(got, ["doubled 1 - 8", "width 1 - 1.5", "width 1 1.5 4"]);
        unwatch("width");
        unwatch("doubled");
        let setter = unsafe { std::mem::transmute::<P, SetReal>(m.imp) };
        setter(o, m.sel, 5.0);
        assert!(said().is_empty());

        // An object further along a path, and then another in its place.
        let (a, b) = (objc_alloc_init(c), objc_alloc_init(c));
        set("next", a);
        watch("next.count", NEW);
        send(a, "setValue:forKey:", &[int(3) as usize, text("count") as usize]);
        set("next", b);
        send(b, "setValue:forKey:", &[int(9) as usize, text("count") as usize]);
        send(a, "setValue:forKey:", &[int(4) as usize, text("count") as usize]);
        assert_eq!(said(), ["next.count 1 - 3", "next.count 1 - 0", "next.count 1 - 9"]);
        unwatch("next.count");

        // A list that is changed in place.
        watch("names", NEW | OLD);
        let l = send(o, "mutableArrayValueForKey:", &[text("names") as usize]);
        send(l, "addObject:", &[text("one") as usize]);
        send(l, "addObject:", &[text("two") as usize]);
        send(l, "removeObjectAtIndex:", &[0]);
        assert_eq!(said().iter().map(|s| s.split(' ').nth(1).unwrap().to_owned()).collect::<Vec<_>>(), ["2", "2", "3"]);
        assert_eq!(string(send(get("names"), "componentsJoinedByString:", &[text(",") as usize])).unwrap(), "two");
        unwatch("names");
        assert_eq!(asks_real(send(array(vec![o, o]), "valueForKeyPath:", &[text("@sum.width") as usize]), "doubleValue"), 10.0);
        assert_eq!(observer_count(o), 0);
    }
}
