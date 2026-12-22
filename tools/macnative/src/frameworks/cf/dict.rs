//! CFDictionary. Lookups use the key equal callback. CFEqual of two dictionaries uses CFEqual.

use super::{alloc_obj, header, is_mutable, mix, release, retain, CFTypeRef, TYPE_DICTIONARY};
use std::sync::Mutex;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct KeyCbs {
    pub version: i64,
    pub retain: Option<extern "C" fn(CFTypeRef, CFTypeRef) -> CFTypeRef>,
    pub release: Option<extern "C" fn(CFTypeRef, CFTypeRef)>,
    pub copy_description: Option<extern "C" fn(CFTypeRef) -> CFTypeRef>,
    pub equal: Option<extern "C" fn(CFTypeRef, CFTypeRef) -> u8>,
    pub hash: Option<extern "C" fn(CFTypeRef) -> u64>,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ValCbs {
    pub version: i64,
    pub retain: Option<extern "C" fn(CFTypeRef, CFTypeRef) -> CFTypeRef>,
    pub release: Option<extern "C" fn(CFTypeRef, CFTypeRef)>,
    pub copy_description: Option<extern "C" fn(CFTypeRef) -> CFTypeRef>,
    pub equal: Option<extern "C" fn(CFTypeRef, CFTypeRef) -> u8>,
}

#[repr(C)]
struct Obj {
    _hdr: super::Header,
    pairs: Mutex<Vec<(CFTypeRef, CFTypeRef)>>,
    keys: KeyCbs,
    vals: ValCbs,
}

extern "C" fn type_retain(_a: CFTypeRef, v: CFTypeRef) -> CFTypeRef {
    if !v.is_null() {
        retain(v);
    }
    v
}
extern "C" fn type_release(_a: CFTypeRef, v: CFTypeRef) {
    if !v.is_null() {
        release(v);
    }
}
extern "C" fn type_equal(a: CFTypeRef, b: CFTypeRef) -> u8 {
    u8::from(super::equal(a, b))
}
extern "C" fn type_hash(v: CFTypeRef) -> u64 {
    super::hash_obj(v)
}
extern "C" fn type_desc(v: CFTypeRef) -> CFTypeRef {
    super::string::from_str(&super::describe(v))
}
extern "C" fn copy_string_retain(a: CFTypeRef, v: CFTypeRef) -> CFTypeRef {
    if super::type_id(v) == super::TYPE_STRING as usize {
        super::string::owned_copy(v)
    } else {
        type_retain(a, v)
    }
}

pub(super) fn type_key_callbacks() -> *const KeyCbs {
    &KEY_CBS
}
pub(super) fn type_val_callbacks() -> *const ValCbs {
    &VAL_CBS
}

static KEY_CBS: KeyCbs = KeyCbs {
    version: 0,
    retain: Some(type_retain),
    release: Some(type_release),
    copy_description: Some(type_desc),
    equal: Some(type_equal),
    hash: Some(type_hash),
};
static VAL_CBS: ValCbs = ValCbs {
    version: 0,
    retain: Some(type_retain),
    release: Some(type_release),
    copy_description: Some(type_desc),
    equal: Some(type_equal),
};
static COPY_KEY_CBS: KeyCbs = KeyCbs {
    version: 0,
    retain: Some(copy_string_retain),
    release: Some(type_release),
    copy_description: Some(type_desc),
    equal: Some(type_equal),
    hash: Some(type_hash),
};

fn read_key(p: *const KeyCbs) -> KeyCbs {
    if p.is_null() {
        KeyCbs { version: 0, retain: None, release: None, copy_description: None, equal: None, hash: None }
    } else {
        unsafe { std::ptr::read_unaligned(p) }
    }
}
fn read_val(p: *const ValCbs) -> ValCbs {
    if p.is_null() {
        ValCbs { version: 0, retain: None, release: None, copy_description: None, equal: None }
    } else {
        unsafe { std::ptr::read_unaligned(p) }
    }
}
fn keep(retain_cb: Option<extern "C" fn(CFTypeRef, CFTypeRef) -> CFTypeRef>, v: CFTypeRef) -> CFTypeRef {
    match retain_cb {
        Some(f) => f(std::ptr::null(), v),
        None => v,
    }
}
fn drop_one(release_cb: Option<extern "C" fn(CFTypeRef, CFTypeRef)>, v: CFTypeRef) {
    if let Some(f) = release_cb {
        f(std::ptr::null(), v);
    }
}
fn same(equal_cb: Option<extern "C" fn(CFTypeRef, CFTypeRef) -> u8>, a: CFTypeRef, b: CFTypeRef) -> bool {
    match equal_cb {
        Some(f) => f(a, b) != 0,
        None => a == b,
    }
}

fn with<T>(p: CFTypeRef, f: impl FnOnce(&mut Vec<(CFTypeRef, CFTypeRef)>, &KeyCbs, &ValCbs) -> T) -> Option<T> {
    if super::type_id(p) != TYPE_DICTIONARY as usize {
        // An NSDictionary with storage of its own (a constant literal, a program subclass): read
        // a snapshot. It is immutable to CF, so writes through `with` are never kept.
        let mut pairs = super::foreign::dict_pairs(p)?;
        return Some(f(&mut pairs, &KEY_CBS, &VAL_CBS));
    }
    let o = unsafe { &*(p as *const Obj) };
    let mut pairs = o.pairs.lock().unwrap_or_else(|e| e.into_inner());
    Some(f(&mut pairs, &o.keys, &o.vals))
}

fn make(pairs: Vec<(CFTypeRef, CFTypeRef)>, keys: KeyCbs, vals: ValCbs, mutable: bool) -> CFTypeRef {
    alloc_obj(Obj { _hdr: header(TYPE_DICTIONARY, false, mutable), pairs: Mutex::new(pairs), keys, vals }) as CFTypeRef
}

pub(crate) fn pairs_of(p: CFTypeRef) -> Option<Vec<(CFTypeRef, CFTypeRef)>> {
    with(p, |pairs, _, _| pairs.clone())
}

pub(super) fn equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    let (Some(aa), Some(bb)) = (pairs_of(a), pairs_of(b)) else { return false };
    if aa.len() != bb.len() {
        return false;
    }
    aa.iter().all(|(k, v)| bb.iter().any(|(k2, v2)| super::equal(*k, *k2) && super::equal(*v, *v2)))
}
pub(super) fn hash(p: CFTypeRef) -> u64 {
    let mut h = 0x9e3779b9u64;
    if let Some(pairs) = pairs_of(p) {
        for (k, v) in pairs {
            h = mix(h, super::hash_obj(k));
            h = mix(h, super::hash_obj(v));
        }
    }
    h
}
pub(super) fn describe(p: CFTypeRef, depth: u32) -> String {
    let Some(pairs) = pairs_of(p) else { return "{}".into() };
    let parts: Vec<String> = pairs
        .iter()
        .map(|(k, v)| format!("{} = {}", super::describe_depth(*k, depth + 1), super::describe_depth(*v, depth + 1)))
        .collect();
    format!("{{{}}}", parts.join("; "))
}
pub(super) fn destroy(p: CFTypeRef) {
    let o = unsafe { Box::from_raw(p as *mut Obj) };
    let pairs = o.pairs.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let (keys, vals) = (o.keys, o.vals);
    drop(o);
    for (k, v) in pairs {
        drop_one(keys.release, k);
        drop_one(vals.release, v);
    }
}

pub(crate) fn create_typed(keys: &[CFTypeRef], vals: &[CFTypeRef]) -> CFTypeRef {
    unsafe { cf_dictionary_create(std::ptr::null(), keys.as_ptr(), vals.as_ptr(), keys.len() as i64, &KEY_CBS, &VAL_CBS) }
}

pub(crate) fn get(p: CFTypeRef, key: CFTypeRef) -> CFTypeRef {
    with(p, |pairs, keys, _| {
        pairs.iter().find(|(k, _)| same(keys.equal, *k, key)).map(|(_, v)| *v).unwrap_or(std::ptr::null())
    })
    .unwrap_or(std::ptr::null())
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    match n {
        "kCFTypeDictionaryKeyCallBacks" => Some(&KEY_CBS as *const KeyCbs as u64),
        "kCFTypeDictionaryValueCallBacks" => Some(&VAL_CBS as *const ValCbs as u64),
        "kCFCopyStringDictionaryKeyCallBacks" => Some(&COPY_KEY_CBS as *const KeyCbs as u64),
        "CFDictionaryGetTypeID" => Some(cf_dictionary_get_type_id as u64),
        "CFDictionaryCreate" => Some(cf_dictionary_create as u64),
        "CFDictionaryCreateMutable" => Some(cf_dictionary_create_mutable as u64),
        "CFDictionaryCreateCopy" => Some(cf_dictionary_create_copy as u64),
        "CFDictionaryCreateMutableCopy" => Some(cf_dictionary_create_mutable_copy as u64),
        "CFDictionaryGetCount" => Some(cf_dictionary_get_count as u64),
        "CFDictionaryGetValue" => Some(cf_dictionary_get_value as u64),
        "CFDictionaryGetValueIfPresent" => Some(cf_dictionary_get_value_if_present as u64),
        "CFDictionaryContainsKey" => Some(cf_dictionary_contains_key as u64),
        "CFDictionaryContainsValue" => Some(cf_dictionary_contains_value as u64),
        "CFDictionaryAddValue" => Some(cf_dictionary_add_value as u64),
        "CFDictionarySetValue" => Some(cf_dictionary_set_value as u64),
        "CFDictionaryReplaceValue" => Some(cf_dictionary_replace_value as u64),
        "CFDictionaryRemoveValue" => Some(cf_dictionary_remove_value as u64),
        "CFDictionaryRemoveAllValues" => Some(cf_dictionary_remove_all_values as u64),
        "CFDictionaryGetKeysAndValues" => Some(cf_dictionary_get_keys_and_values as u64),
        "CFDictionaryApplyFunction" => Some(cf_dictionary_apply_function as u64),
        _ => None,
    }
}

pub(super) unsafe extern "C" fn cf_dictionary_get_type_id() -> usize {
    TYPE_DICTIONARY as usize
}
pub(super) unsafe extern "C" fn cf_dictionary_create(_a: CFTypeRef, keys: *const CFTypeRef, vals: *const CFTypeRef, n: i64, key_cb: *const KeyCbs, val_cb: *const ValCbs) -> CFTypeRef {
    if n < 0 || (n > 0 && (keys.is_null() || vals.is_null())) {
        return std::ptr::null();
    }
    let key_cb = read_key(key_cb);
    let val_cb = read_val(val_cb);
    let mut pairs = Vec::with_capacity(n.max(0) as usize);
    for i in 0..n.max(0) as usize {
        pairs.push((keep(key_cb.retain, *keys.add(i)), keep(val_cb.retain, *vals.add(i))));
    }
    make(pairs, key_cb, val_cb, false)
}
pub(super) unsafe extern "C" fn cf_dictionary_create_mutable(_a: CFTypeRef, _cap: i64, key_cb: *const KeyCbs, val_cb: *const ValCbs) -> CFTypeRef {
    make(Vec::new(), read_key(key_cb), read_val(val_cb), true)
}
pub(super) unsafe extern "C" fn cf_dictionary_create_copy(a: CFTypeRef, src: CFTypeRef) -> CFTypeRef {
    let Some(pairs) = pairs_of(src) else { return std::ptr::null() };
    let (keys, vals): (Vec<_>, Vec<_>) = pairs.into_iter().unzip();
    let (kc, vc) = callbacks_of(src);
    cf_dictionary_create(a, keys.as_ptr(), vals.as_ptr(), keys.len() as i64, &kc, &vc)
}
fn callbacks_of(src: CFTypeRef) -> (KeyCbs, ValCbs) {
    if super::type_id(src) == TYPE_DICTIONARY as usize {
        let o = unsafe { &*(src as *const Obj) };
        (o.keys, o.vals)
    } else {
        (KEY_CBS, VAL_CBS)
    }
}
pub(super) unsafe extern "C" fn cf_dictionary_create_mutable_copy(a: CFTypeRef, cap: i64, src: CFTypeRef) -> CFTypeRef {
    let copy = cf_dictionary_create_copy(a, src);
    if copy.is_null() {
        return cf_dictionary_create_mutable(a, cap, &KEY_CBS, &VAL_CBS);
    }
    let o = unsafe { &*(copy as *const Obj) };
    let pairs = std::mem::take(&mut *o.pairs.lock().unwrap_or_else(|e| e.into_inner()));
    let (keys, vals) = (o.keys, o.vals);
    release(copy);
    make(pairs, keys, vals, true)
}
pub(super) unsafe extern "C" fn cf_dictionary_get_count(p: CFTypeRef) -> i64 {
    with(p, |pairs, _, _| pairs.len() as i64).unwrap_or(0)
}
pub(super) unsafe extern "C" fn cf_dictionary_get_value(p: CFTypeRef, key: CFTypeRef) -> CFTypeRef {
    get(p, key)
}
pub(super) unsafe extern "C" fn cf_dictionary_get_value_if_present(p: CFTypeRef, key: CFTypeRef, out: *mut CFTypeRef) -> u8 {
    let v = get(p, key);
    let present = with(p, |pairs, keys, _| pairs.iter().any(|(k, _)| same(keys.equal, *k, key))).unwrap_or(false);
    if present && !out.is_null() {
        *out = v;
    }
    u8::from(present)
}
pub(super) unsafe extern "C" fn cf_dictionary_contains_key(p: CFTypeRef, key: CFTypeRef) -> u8 {
    cf_dictionary_get_value_if_present(p, key, std::ptr::null_mut())
}
pub(super) unsafe extern "C" fn cf_dictionary_contains_value(p: CFTypeRef, val: CFTypeRef) -> u8 {
    u8::from(with(p, |pairs, _, vals| pairs.iter().any(|(_, v)| same(vals.equal, *v, val))).unwrap_or(false))
}
pub(super) unsafe extern "C" fn cf_dictionary_add_value(p: CFTypeRef, key: CFTypeRef, val: CFTypeRef) {
    if !is_mutable(p) {
        return;
    }
    if cf_dictionary_contains_key(p, key) != 0 {
        return;
    }
    let Some((k, v, kr, vr)) = with(p, |_, keys, vals| (keep(keys.retain, key), keep(vals.retain, val), keys.release, vals.release)) else {
        return;
    };
    let placed = with(p, |pairs, keys, _| {
        if pairs.iter().any(|(ek, _)| same(keys.equal, *ek, key)) {
            false
        } else {
            pairs.push((k, v));
            true
        }
    });
    if placed == Some(false) {
        drop_one(kr, k);
        drop_one(vr, v);
    }
}
pub(super) unsafe extern "C" fn cf_dictionary_set_value(p: CFTypeRef, key: CFTypeRef, val: CFTypeRef) {
    if !is_mutable(p) {
        return;
    }
    let Some((nk, nv, krel)) = with(p, |_, keys, vals| (keep(keys.retain, key), keep(vals.retain, val), keys.release)) else {
        return;
    };
    let mut nk = Some(nk);
    let mut nv = Some(nv);
    let release_new_key = with(p, |pairs, keys, vals| {
        if let Some(slot) = pairs.iter_mut().find(|(ek, _)| same(keys.equal, *ek, key)) {
            let prev_v = slot.1;
            slot.1 = nv.take().unwrap();
            drop_one(vals.release, prev_v);
            true
        } else {
            pairs.push((nk.take().unwrap(), nv.take().unwrap()));
            false
        }
    })
    .unwrap_or(true);
    if release_new_key {
        if let Some(k) = nk {
            drop_one(krel, k);
        }
    }
}
pub(super) unsafe extern "C" fn cf_dictionary_replace_value(p: CFTypeRef, key: CFTypeRef, val: CFTypeRef) {
    if !is_mutable(p) || cf_dictionary_contains_key(p, key) == 0 {
        return;
    }
    cf_dictionary_set_value(p, key, val);
}
pub(super) unsafe extern "C" fn cf_dictionary_remove_value(p: CFTypeRef, key: CFTypeRef) {
    if !is_mutable(p) {
        return;
    }
    let removed = with(p, |pairs, keys, vals| {
        if let Some(i) = pairs.iter().position(|(k, _)| same(keys.equal, *k, key)) {
            let (k, v) = pairs.remove(i);
            Some((k, v, keys.release, vals.release))
        } else {
            None
        }
    });
    if let Some(Some((k, v, kr, vr))) = removed {
        drop_one(kr, k);
        drop_one(vr, v);
    }
}
pub(super) unsafe extern "C" fn cf_dictionary_remove_all_values(p: CFTypeRef) {
    if !is_mutable(p) {
        return;
    }
    let removed = with(p, |pairs, keys, vals| {
        let taken = std::mem::take(pairs);
        (taken, keys.release, vals.release)
    });
    if let Some((taken, kr, vr)) = removed {
        for (k, v) in taken {
            drop_one(kr, k);
            drop_one(vr, v);
        }
    }
}
pub(super) unsafe extern "C" fn cf_dictionary_get_keys_and_values(p: CFTypeRef, keys_out: *mut CFTypeRef, vals_out: *mut CFTypeRef) {
    let _ = with(p, |pairs, _, _| {
        for (i, (k, v)) in pairs.iter().enumerate() {
            if !keys_out.is_null() {
                *keys_out.add(i) = *k;
            }
            if !vals_out.is_null() {
                *vals_out.add(i) = *v;
            }
        }
    });
}
pub(super) unsafe extern "C" fn cf_dictionary_apply_function(p: CFTypeRef, applier: Option<extern "C" fn(CFTypeRef, CFTypeRef, *mut std::ffi::c_void)>, ctx: *mut std::ffi::c_void) {
    let Some(f) = applier else { return };
    let Some(pairs) = pairs_of(p) else { return };
    for (k, v) in pairs {
        f(k, v, ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_and_callbacks_size() {
        assert_eq!(std::mem::size_of::<KeyCbs>(), 48);
        assert_eq!(std::mem::size_of::<ValCbs>(), 40);
        let d = unsafe { cf_dictionary_create_mutable(std::ptr::null(), 0, &KEY_CBS, &VAL_CBS) };
        let k = super::super::string::from_str("name");
        let v = super::super::string::from_str("obuntu");
        unsafe { cf_dictionary_set_value(d, k, v) };
        assert!(super::super::equal(unsafe { cf_dictionary_get_value(d, k) }, v));
        assert_eq!(unsafe { cf_dictionary_get_count(d) }, 1);
        let k2 = super::super::string::from_str("name");
        assert!(super::super::equal(unsafe { cf_dictionary_get_value(d, k2) }, v));
        assert!(super::super::resolve("_kCFTypeDictionaryKeyCallBacks").is_some());
        super::super::release(d);
        super::super::release(k);
        super::super::release(v);
        super::super::release(k2);
    }
}
