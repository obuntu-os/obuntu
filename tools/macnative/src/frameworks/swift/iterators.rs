//! Iterators over hashed collections and Foundation collections.
//!
//! `_HashTable.Iterator` walks a bitmap: `{ words, bucketMask, wordIndex, word }`. The iterator of a
//! native dictionary or set prefixes its storage; `Dictionary.Iterator` / `Set.Iterator` are an
//! enum of that and an object iterating a bridged `NSDictionary` / `NSSet`, told apart by the top
//! bit of the first word. Compiled code advances native iterators itself.

#![allow(non_snake_case)]

use super::abi::{self, rd64, rd8, wr64, Frame};
use super::{heap, interop, metadata, protocols, stdlib};
use crate::frameworks::objc;
use std::sync::OnceLock;

const ITERATOR_WORDS: u64 = 5;
const COCOA: u64 = 1 << 63;
/// Word bitmap of a hashed collection's storage, and its log2 bucket count.
const STORAGE_SCALE: u64 = 32;
const STORAGE_WORDS: u64 = 64;

// _NativeDictionary.makeIterator() / _NativeSet.makeIterator(): consumes the storage
extern "C" fn body_native_make(f: &mut Frame) {
    let storage = f.arg(0);
    let buckets = 1u64 << rd8(storage + STORAGE_SCALE);
    let words = storage + STORAGE_WORDS;
    let first = rd64(words) & if buckets < 64 { (1 << buckets) - 1 } else { u64::MAX };
    for (i, w) in [storage, words, buckets - 1, 0, first].into_iter().enumerate() {
        wr64(f.indirect + 8 * i as u64, w);
    }
}
crate::swift_entry!(obuntu_it_native_make, body_native_make);

// Dictionary.Iterator(_native:) / Set.Iterator(_native:): takes the native iterator over
extern "C" fn body_wrap_native(f: &mut Frame) {
    for i in 0..ITERATOR_WORDS {
        wr64(f.indirect + 8 * i, rd64(f.arg(0) + 8 * i));
    }
}
crate::swift_entry!(obuntu_it_wrap_native, body_wrap_native);

// Dictionary.Iterator(_cocoa:) / Set.Iterator(_cocoa:)
extern "C" fn body_wrap_cocoa(f: &mut Frame) {
    wr64(f.indirect, f.arg(0) | COCOA);
    for i in 1..ITERATOR_WORDS {
        wr64(f.indirect + 8 * i, 0);
    }
}
crate::swift_entry!(obuntu_it_wrap_cocoa, body_wrap_cocoa);

// __CocoaSet.Iterator / __CocoaDictionary.Iterator: { header, elements (NSArray), position, dictionary }
const OBJ_ELEMENTS: u64 = 16;
const OBJ_POSITION: u64 = 24;
const OBJ_DICTIONARY: u64 = 32;
const OBJ_SIZE: u32 = 40;

extern "C" fn body_cocoa_destroy(f: &mut Frame) {
    interop::objc_release(rd64(f.self_ + OBJ_ELEMENTS));
    interop::objc_release(rd64(f.self_ + OBJ_DICTIONARY));
    heap::swift_deallocObject(f.self_, OBJ_SIZE as usize, 7);
}
crate::swift_entry!(obuntu_it_cocoa_destroy, body_cocoa_destroy);

fn cocoa_iterator(elements: u64, dictionary: u64) -> u64 {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    let t = T.get_or_init(|| stdlib::make_class_type("Swift", "__CocoaCollection.Iterator", OBJ_SIZE, crate::entry_addr!(obuntu_it_cocoa_destroy)));
    let obj = heap::swift_allocObject(t.1, OBJ_SIZE as usize, 7);
    wr64(obj + OBJ_ELEMENTS, interop::objc_retain(elements));
    wr64(obj + OBJ_POSITION, 0);
    wr64(obj + OBJ_DICTIONARY, dictionary);
    obj
}

// makeIterator() (__owned self)
extern "C" fn body_cocoa_set_make(f: &mut Frame) {
    let set = f.arg(0);
    let it = cocoa_iterator(unsafe { objc::msg_send(set, "allObjects", &[]) }, 0);
    interop::objc_release(set);
    f.ret1(it);
}
crate::swift_entry!(obuntu_it_cocoa_set_make, body_cocoa_set_make);
extern "C" fn body_cocoa_dict_make(f: &mut Frame) {
    let dict = f.arg(0);
    f.ret1(cocoa_iterator(unsafe { objc::msg_send(dict, "allKeys", &[]) }, dict));
}
crate::swift_entry!(obuntu_it_cocoa_dict_make, body_cocoa_dict_make);

/// Next element (borrowed), or 0 at the end.
fn cocoa_next(it: u64) -> u64 {
    let (a, i) = (rd64(it + OBJ_ELEMENTS), rd64(it + OBJ_POSITION));
    if i >= unsafe { objc::msg_send(a, "count", &[]) } {
        return 0;
    }
    wr64(it + OBJ_POSITION, i + 1);
    unsafe { objc::msg_send(a, "objectAtIndex:", &[i]) }
}
// __CocoaSet.Iterator.next() -> AnyObject?
extern "C" fn body_cocoa_set_next(f: &mut Frame) {
    f.ret1(interop::objc_retain(cocoa_next(f.self_)));
}
crate::swift_entry!(obuntu_it_cocoa_set_next, body_cocoa_set_next);
// __CocoaDictionary.Iterator.next() -> (key: AnyObject, value: AnyObject)?
extern "C" fn body_cocoa_dict_next(f: &mut Frame) {
    let k = cocoa_next(f.self_);
    let v = if k != 0 { unsafe { objc::msg_send(rd64(f.self_ + OBJ_DICTIONARY), "objectForKey:", &[k]) } } else { 0 };
    f.ret2(interop::objc_retain(k), interop::objc_retain(v));
}
crate::swift_entry!(obuntu_it_cocoa_dict_next, body_cocoa_dict_next);

// ---------------------------------------------------------------- NSFastEnumerationIterator

// Resilient struct: { elements: NSArray, position: Int }
fn t_fast_enumeration() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| stdlib::make_struct_type("Foundation", "NSFastEnumerationIterator", &[metadata::any_object_metadata(), stdlib::md_int()]))
}
extern "C" fn ma_fast_enumeration(_req: u64) -> metadata::MetadataResponse {
    metadata::MetadataResponse { value: t_fast_enumeration().1, state: metadata::STATE_COMPLETE }
}

// NSArray.makeIterator() / NSSet / NSDictionary / NSEnumerator: what fast enumeration would visit
extern "C" fn body_fast_make(f: &mut Frame) {
    let o = f.self_;
    let is = |c: &str| interop::is_subclass_of(objc::object_get_class(o), objc::class_by_name(c));
    let elements = if is("NSArray") {
        o
    } else if is("NSDictionary") {
        unsafe { objc::msg_send(o, "allKeys", &[]) }
    } else {
        unsafe { objc::msg_send(o, "allObjects", &[]) }
    };
    wr64(f.indirect, interop::objc_retain(elements));
    wr64(f.indirect + 8, 0);
}
crate::swift_entry!(obuntu_it_fast_make, body_fast_make);

// next() -> Any?
extern "C" fn body_fast_next(f: &mut Frame) {
    let (it, out) = (f.self_, f.indirect);
    let (a, i) = (rd64(it), rd64(it + 8));
    if i >= unsafe { objc::msg_send(a, "count", &[]) } {
        // nil `Any?`: no type
        for w in 0..4 {
            wr64(out + 8 * w, 0);
        }
        return;
    }
    wr64(it + 8, i + 1);
    let o = interop::objc_retain(unsafe { objc::msg_send(a, "objectAtIndex:", &[i]) });
    wr64(out, o);
    wr64(out + 24, interop::swift_getObjectType(o));
}
crate::swift_entry!(obuntu_it_fast_next, body_fast_next);

/// `NSFastEnumerationIterator: IteratorProtocol`
fn fast_enumeration_table() -> u64 {
    static W: OnceLock<u64> = OnceLock::new();
    *W.get_or_init(|| {
        let p = stdlib::proto_iterator();
        let w = stdlib::make_witness_table(p, t_fast_enumeration().0, &[crate::entry_addr!(obuntu_it_fast_next)]);
        let element = protocols::requirement("_$s7ElementStTl").unwrap() - super::desc::protocol_requirements_start(p);
        wr64(w + 8 + element, metadata::any_metadata());
        w
    })
}

pub fn resolve(name: &str) -> Option<u64> {
    Some(match name.strip_prefix("_$s")? {
        "s17_NativeDictionaryV12makeIteratorAB0D0Vyxq__GyF" | "s10_NativeSetV12makeIteratorAB0D0Vyx_GyF" => crate::entry_addr!(obuntu_it_native_make),
        "SD8IteratorV7_nativeAByxq__Gs17_NativeDictionaryVAAVyxq__Gn_tcfC" | "Sh8IteratorV7_nativeAByx_Gs10_NativeSetVAAVyx_Gn_tcfC" => {
            crate::entry_addr!(obuntu_it_wrap_native)
        }
        "SD8IteratorV6_cocoaAByxq__Gs17__CocoaDictionaryVAACn_tcfC" | "Sh8IteratorV6_cocoaAByx_Gs10__CocoaSetVAACn_tcfC" => {
            crate::entry_addr!(obuntu_it_wrap_cocoa)
        }
        "s10__CocoaSetV12makeIteratorAB0D0CyF" => crate::entry_addr!(obuntu_it_cocoa_set_make),
        "s17__CocoaDictionaryV12makeIteratorAB0D0CyF" => crate::entry_addr!(obuntu_it_cocoa_dict_make),
        "s10__CocoaSetV8IteratorC4nextyXlSgyF" => crate::entry_addr!(obuntu_it_cocoa_set_next),
        "s17__CocoaDictionaryV8IteratorC4nextyXl3key_yXl5valuetSgyF" => crate::entry_addr!(obuntu_it_cocoa_dict_next),
        "So7NSArrayC10FoundationE12makeIteratorAC017NSFastEnumerationD0VyF"
        | "So5NSSetC10FoundationE12makeIteratorAC017NSFastEnumerationD0VyF"
        | "So12NSEnumeratorC10FoundationE12makeIteratorAC017NSFastEnumerationD0VyF" => crate::entry_addr!(obuntu_it_fast_make),
        "10Foundation25NSFastEnumerationIteratorV4nextypSgyF" => crate::entry_addr!(obuntu_it_fast_next),
        "10Foundation25NSFastEnumerationIteratorVMa" => ma_fast_enumeration as *const () as u64,
        "10Foundation25NSFastEnumerationIteratorVMn" => t_fast_enumeration().0,
        "10Foundation25NSFastEnumerationIteratorVN" => t_fast_enumeration().1,
        "10Foundation25NSFastEnumerationIteratorVStAAMc" => rd64(fast_enumeration_table()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(f: u64, self_: u64, args: &[u64], out: u64) -> [u64; 4] {
        let mut c = abi::SwiftCall { func: f, self_, indirect: out, ..Default::default() };
        c.gpr[..args.len()].copy_from_slice(args);
        abi::invoke(&mut c);
        c.ret
    }

    #[test]
    fn native_iterator_covers_every_bucket() {
        super::super::ensure();
        let set = stdlib::alloc_dict_storage(stdlib::md_int(), 0, 20);
        for i in 0..10u64 {
            stdlib::dict_storage_insert(set, stdlib::md_int(), 0, &i as *const u64 as u64, 0, i.wrapping_mul(0x9e37_79b9), true);
        }
        let mut it = [0u64; 5];
        call(resolve("_$ss10_NativeSetV12makeIteratorAB0D0Vyx_GyF").unwrap(), 0, &[set], it.as_mut_ptr() as u64);
        assert_eq!(it[0], set);
        let words = (it[2] + 1).div_ceil(64);
        let mask = if it[2] < 63 { (1u64 << (it[2] + 1)) - 1 } else { u64::MAX };
        let occupied: u32 = (0..words)
            .map(|w| (rd64(it[1] + 8 * w) & if w == 0 { mask } else { u64::MAX }).count_ones())
            .sum();
        assert_eq!(occupied, 10);
        assert_eq!(it[4], rd64(it[1]) & mask);
    }

    #[test]
    fn cocoa_and_fast_enumeration() {
        super::super::ensure();
        use crate::frameworks::corefoundation::cf::bridge;
        let (a, b) = (bridge::str_new("a", false), bridge::str_new("b", false));
        let array = bridge::arr_new(&[a, b], false) as u64;
        let mut it = [0u64; 2];
        call(crate::entry_addr!(obuntu_it_fast_make), array, &[], it.as_mut_ptr() as u64);
        let next = resolve("_$s10Foundation25NSFastEnumerationIteratorV4nextypSgyF").unwrap();
        let mut seen = Vec::new();
        loop {
            let mut any = [0u64; 4];
            call(next, it.as_mut_ptr() as u64, &[], any.as_mut_ptr() as u64);
            if any[3] == 0 {
                break;
            }
            seen.push(any[0]);
        }
        assert_eq!(seen, [a as u64, b as u64]);
        let dict = bridge::dict_from(&[a], &[b], false) as u64;
        let iterator = call(crate::entry_addr!(obuntu_it_cocoa_dict_make), 0, &[dict], 0)[0];
        let r = call(crate::entry_addr!(obuntu_it_cocoa_dict_next), iterator, &[], 0);
        assert_eq!((r[0], r[1]), (a as u64, b as u64));
        assert_eq!(call(crate::entry_addr!(obuntu_it_cocoa_dict_next), iterator, &[], 0)[0], 0);
    }
}
