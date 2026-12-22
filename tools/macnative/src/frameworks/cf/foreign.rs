//! NSArray / NSDictionary objects whose storage is not a CFArray / CFDictionary.
//!
//! Toll-free bridging works both ways on macOS: `CFArrayGetCount` on any NSArray calls its
//! primitive methods. Two kinds of such objects reach CF here:
//!
//! * the compiler's constant literals (`@[...]` / `@{...}` built with constant-literal support):
//!   `NSConstantArray { isa, count, objects }` and
//!   `NSConstantDictionary { isa, options, count, keys, objects }`, read straight from their
//!   read-only storage;
//! * NSArray / NSDictionary subclasses the program defines (or Swift's bridged storage), read
//!   through the primitive methods they override (`count` + `objectAtIndex:`,
//!   `count` + `objectForKey:` + `keyEnumerator`).
//!
//! Foundation's own NSArray / NSDictionary methods are implemented on top of CF, so a subclass
//! that does not override the primitives has no storage of its own and is not read here.

use super::CFTypeRef;
use crate::frameworks::objc;
use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};

/// A class pointer looked up on first use; 0 (not registered yet) is not cached.
struct ClassSlot {
    name: &'static str,
    cls: AtomicU64,
}
impl ClassSlot {
    const fn new(name: &'static str) -> Self {
        Self { name, cls: AtomicU64::new(0) }
    }
    fn get(&self) -> u64 {
        let c = self.cls.load(Ordering::Relaxed);
        if c != 0 {
            return c;
        }
        let c = objc::class_by_name(self.name);
        if c != 0 {
            self.cls.store(c, Ordering::Relaxed);
        }
        c
    }
}

static CONST_ARRAY: ClassSlot = ClassSlot::new("NSConstantArray");
static CONST_DICT: ClassSlot = ClassSlot::new("NSConstantDictionary");
static NS_ARRAY: ClassSlot = ClassSlot::new("NSArray");
static NS_DICT: ClassSlot = ClassSlot::new("NSDictionary");

thread_local! {
    /// Set while a subclass primitive runs, so a primitive that calls back into CF on itself
    /// reads as empty instead of recursing.
    static IN_PRIMITIVE: Cell<bool> = const { Cell::new(false) };
}

/// The isa of a plausible heap Objective-C object that is not one of CF's own objects.
fn foreign_isa(p: CFTypeRef) -> Option<u64> {
    let a = p as usize;
    if a < 0x1000_0000 || a >= 0x0000_8000_0000_0000 || a & 7 != 0 || super::type_id(p) != 0 {
        return None;
    }
    let isa = unsafe { *(p as *const u64) };
    (isa != 0).then_some(isa)
}

/// `obj`'s class implements `sel` itself (or through a superclass other than `base`'s chain).
fn overrides(obj: u64, base: u64, sel: &str) -> bool {
    let sel = objc::selector(sel);
    let mine = objc::find_method_imp(obj, sel);
    mine != 0 && mine != objc::lookup_imp_and_types(base, sel).0
}

fn is_kind(obj: u64, cls: u64) -> bool {
    cls != 0 && unsafe { objc::msg_send(obj, "isKindOfClass:", &[cls]) } != 0
}

fn guarded<T>(f: impl FnOnce() -> T) -> Option<T> {
    if IN_PRIMITIVE.with(|g| g.replace(true)) {
        return None;
    }
    let out = f();
    IN_PRIMITIVE.with(|g| g.set(false));
    Some(out)
}

unsafe fn read_ids(base: *const u64, n: usize) -> Vec<CFTypeRef> {
    if base.is_null() {
        return Vec::new();
    }
    (0..n).map(|i| *base.add(i) as CFTypeRef).collect()
}

/// The elements of an NSArray that is not a CFArray; `None` for anything else.
pub(crate) fn array_items(p: CFTypeRef) -> Option<Vec<CFTypeRef>> {
    let isa = foreign_isa(p)?;
    if isa == CONST_ARRAY.get() {
        let o = p as *const u64;
        return Some(unsafe { read_ids(*o.add(2) as *const u64, *o.add(1) as usize) });
    }
    if !objc::class_is_registered(isa) {
        return None;
    }
    let obj = p as u64;
    let base = NS_ARRAY.get();
    if !is_kind(obj, base) || !overrides(obj, base, "count") || !overrides(obj, base, "objectAtIndex:") {
        return None;
    }
    guarded(|| unsafe {
        let n = objc::msg_send(obj, "count", &[]);
        (0..n).map(|i| objc::msg_send(obj, "objectAtIndex:", &[i]) as CFTypeRef).collect()
    })
}

/// The key/value pairs of an NSDictionary that is not a CFDictionary; `None` for anything else.
pub(crate) fn dict_pairs(p: CFTypeRef) -> Option<Vec<(CFTypeRef, CFTypeRef)>> {
    let isa = foreign_isa(p)?;
    if isa == CONST_DICT.get() {
        let o = p as *const u64;
        let n = unsafe { *o.add(2) } as usize;
        let keys = unsafe { read_ids(*o.add(3) as *const u64, n) };
        let vals = unsafe { read_ids(*o.add(4) as *const u64, n) };
        if keys.len() != vals.len() {
            return Some(Vec::new());
        }
        return Some(keys.into_iter().zip(vals).collect());
    }
    if !objc::class_is_registered(isa) {
        return None;
    }
    let obj = p as u64;
    let base = NS_DICT.get();
    if !is_kind(obj, base) || !overrides(obj, base, "objectForKey:") || !overrides(obj, base, "keyEnumerator") {
        return None;
    }
    guarded(|| unsafe {
        let mut pairs = Vec::new();
        let en = objc::msg_send(obj, "keyEnumerator", &[]);
        if en == 0 {
            return pairs;
        }
        let n = objc::msg_send(obj, "count", &[]);
        // `count` bounds the walk: an enumerator that never returns nil cannot hang CF.
        for _ in 0..n {
            let k = objc::msg_send(en, "nextObject", &[]);
            if k == 0 {
                break;
            }
            let v = objc::msg_send(obj, "objectForKey:", &[k]);
            if v != 0 {
                pairs.push((k as CFTypeRef, v as CFTypeRef));
            }
        }
        pairs
    })
}

/// The CF type of a compiler constant literal (0 for anything else). Only compares the isa, so
/// it is cheap enough for hashing and equality of arbitrary objects.
pub(crate) fn literal_type(p: CFTypeRef) -> u16 {
    let Some(isa) = foreign_isa(p) else { return 0 };
    if isa == CONST_ARRAY.get() {
        super::TYPE_ARRAY
    } else if isa == CONST_DICT.get() {
        super::TYPE_DICTIONARY
    } else {
        0
    }
}

/// The CF type an NSArray / NSDictionary that is not a CF object bridges to (0 when it is not one).
pub(crate) fn bridged_type(p: CFTypeRef) -> u16 {
    let Some(isa) = foreign_isa(p) else { return 0 };
    match literal_type(p) {
        0 => {}
        t => return t,
    }
    if !objc::class_is_registered(isa) {
        return 0;
    }
    if array_items(p).is_some() {
        super::TYPE_ARRAY
    } else if dict_pairs(p).is_some() {
        super::TYPE_DICTIONARY
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_memory_is_not_a_collection() {
        let word = [0u64; 4];
        assert!(array_items(word.as_ptr() as CFTypeRef).is_none());
        assert!(dict_pairs(std::ptr::null()).is_none());
        assert_eq!(bridged_type(1 as CFTypeRef), 0);
    }
}
