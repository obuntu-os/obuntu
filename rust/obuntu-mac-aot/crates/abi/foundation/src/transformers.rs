//! `NSValueTransformer`: what makes one value of another, by name.

use crate::support::*;
use std::collections::BTreeMap;
use std::sync::Mutex;

#[derive(Clone, Copy, Default, PartialEq)]
enum Kind {
    #[default]
    Own,
    Not,
    IsNil,
    IsNotNil,
    Archive,
}
static NAMED: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());
const BUILT_IN: [(&str, Kind); 6] = [
    ("NSNegateBoolean", Kind::Not),
    ("NSIsNil", Kind::IsNil),
    ("NSIsNotNil", Kind::IsNotNil),
    ("NSUnarchiveFromData", Kind::Archive),
    ("NSKeyedUnarchiveFromData", Kind::Archive),
    ("NSSecureUnarchiveFromData", Kind::Archive),
];
fn truth(b: bool) -> Id {
    send(class("NSNumber"), "numberWithBool:", &[b as usize])
}
fn kind(o: Id) -> Kind {
    with::<Kind, _>(o, |k| *k)
}
extern "C-unwind" fn set_named(_: Id, _: Sel, t: Id, name: Id) {
    let n = string(name).unwrap_or_default();
    let new = if t.is_null() { 0 } else { objc_retain(t) as usize };
    let mut all = NAMED.lock().unwrap_or_else(|e| e.into_inner());
    let old = if new == 0 { all.remove(&n) } else { all.insert(n, new) };
    drop(all);
    if let Some(old) = old {
        obuntu_abi_objc::dispatch::objc_release(old as Id);
    }
}
extern "C-unwind" fn named(_: Id, _: Sel, name: Id) -> Id {
    let n = string(name).unwrap_or_default();
    if let Some(&t) = NAMED.lock().unwrap_or_else(|e| e.into_inner()).get(&n) {
        return t as Id;
    }
    // An app's own class goes by its name without being told of.
    let c = class(&n);
    if c.is_null() || !asks(c, "isSubclassOfClass:", &[class("NSValueTransformer") as usize]) {
        return NIL;
    }
    let t = objc_autorelease(send(c, "new", &[]));
    set_named(NIL, std::ptr::null(), t, name);
    t
}
extern "C-unwind" fn names(_: Id, _: Sel) -> Id {
    let all: Vec<String> = NAMED.lock().unwrap_or_else(|e| e.into_inner()).keys().cloned().collect();
    array(all.iter().map(|n| text(n)).collect())
}
extern "C-unwind" fn forth(o: Id, _: Sel, v: Id) -> Id {
    let is = !v.is_null() && responds(v, "boolValue") && asks(v, "boolValue", &[]);
    match kind(o) {
        Kind::Own => v,
        Kind::Not => truth(!is),
        Kind::IsNil => truth(v.is_null()),
        Kind::IsNotNil => truth(!v.is_null()),
        Kind::Archive if v.is_null() => NIL,
        Kind::Archive => send(class("NSKeyedUnarchiver"), "unarchiveObjectWithData:", &[v as usize]),
    }
}
extern "C-unwind" fn back(o: Id, s: Sel, v: Id) -> Id {
    match kind(o) {
        Kind::Archive if v.is_null() => NIL,
        Kind::Archive => send(class("NSKeyedArchiver"), "archivedDataWithRootObject:", &[v as usize]),
        Kind::Own => send(o, "transformedValue:", &[v as usize]),
        _ => forth(o, s, v),
    }
}
extern "C-unwind" fn no(_: Id, _: Sel) -> bool {
    false
}
extern "C-unwind" fn yes(_: Id, _: Sel) -> bool {
    true
}
extern "C-unwind" fn result(_: Id, _: Sel) -> Id {
    class("NSObject")
}

pub(crate) fn register() {
    let c = define::<Kind>("NSValueTransformer", "NSObject");
    class_methods(c, &[
        ("setValueTransformer:forName:", set_named as P),
        ("valueTransformerForName:", named as P),
        ("valueTransformerNames", names as P),
        ("allowsReverseTransformation", no as P),
        ("transformedValueClass", result as P),
    ]);
    methods(c, &[("transformedValue:", forth as P), ("reverseTransformedValue:", back as P)]);
    let two_way = define::<Kind>("_NSReversibleValueTransformer", "NSValueTransformer");
    class_methods(two_way, &[("allowsReverseTransformation", yes as P)]);
    let secure = define::<Kind>("NSSecureUnarchiveFromDataTransformer", "_NSReversibleValueTransformer");
    for (n, k) in BUILT_IN {
        let of = match k {
            Kind::IsNil | Kind::IsNotNil => c,
            _ if n == "NSSecureUnarchiveFromData" => secure,
            _ => two_way,
        };
        set_named(NIL, std::ptr::null(), make(of, k), text(n));
    }
}
