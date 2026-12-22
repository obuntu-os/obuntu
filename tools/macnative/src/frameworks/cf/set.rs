//! CFSet. Membership uses the equal callback. `GetValue` returns the stored pointer that matched.

use super::{alloc_obj, header, is_mutable, mix, release, retain, CFTypeRef, TYPE_SET};
use std::sync::Mutex;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Cbs {
    pub version: i64,
    pub retain: Option<extern "C" fn(CFTypeRef, CFTypeRef) -> CFTypeRef>,
    pub release: Option<extern "C" fn(CFTypeRef, CFTypeRef)>,
    pub copy_description: Option<extern "C" fn(CFTypeRef) -> CFTypeRef>,
    pub equal: Option<extern "C" fn(CFTypeRef, CFTypeRef) -> u8>,
    pub hash: Option<extern "C" fn(CFTypeRef) -> u64>,
}

#[repr(C)]
struct Obj {
    _hdr: super::Header,
    items: Mutex<Vec<CFTypeRef>>,
    cbs: Cbs,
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

pub(super) fn type_callbacks() -> *const Cbs {
    &TYPE_CBS
}

static TYPE_CBS: Cbs = Cbs {
    version: 0,
    retain: Some(type_retain),
    release: Some(type_release),
    copy_description: Some(type_desc),
    equal: Some(type_equal),
    hash: Some(type_hash),
};

fn read_cbs(p: *const Cbs) -> Cbs {
    if p.is_null() {
        Cbs { version: 0, retain: None, release: None, copy_description: None, equal: None, hash: None }
    } else {
        unsafe { std::ptr::read_unaligned(p) }
    }
}
fn keep(cbs: &Cbs, v: CFTypeRef) -> CFTypeRef {
    match cbs.retain {
        Some(f) => f(std::ptr::null(), v),
        None => v,
    }
}
fn drop_val(cbs: &Cbs, v: CFTypeRef) {
    if let Some(f) = cbs.release {
        f(std::ptr::null(), v);
    }
}
fn same(cbs: &Cbs, a: CFTypeRef, b: CFTypeRef) -> bool {
    match cbs.equal {
        Some(f) => f(a, b) != 0,
        None => a == b,
    }
}
fn with<T>(p: CFTypeRef, f: impl FnOnce(&mut Vec<CFTypeRef>, &Cbs) -> T) -> Option<T> {
    if super::type_id(p) != TYPE_SET as usize {
        return None;
    }
    let o = unsafe { &*(p as *const Obj) };
    let mut items = o.items.lock().unwrap_or_else(|e| e.into_inner());
    Some(f(&mut items, &o.cbs))
}
pub(super) fn empty() -> CFTypeRef {
    make(Vec::new(), TYPE_CBS, false)
}

fn make(items: Vec<CFTypeRef>, cbs: Cbs, mutable: bool) -> CFTypeRef {
    alloc_obj(Obj { _hdr: header(TYPE_SET, false, mutable), items: Mutex::new(items), cbs }) as CFTypeRef
}
pub(super) fn values(p: CFTypeRef) -> Option<Vec<CFTypeRef>> {
    with(p, |items, _| items.clone())
}
pub(super) fn equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    let (Some(aa), Some(bb)) = (values(a), values(b)) else { return false };
    aa.len() == bb.len() && aa.iter().all(|x| bb.iter().any(|y| super::equal(*x, *y)))
}
pub(super) fn hash(p: CFTypeRef) -> u64 {
    let mut h = 0x517cc1b7u64;
    if let Some(v) = values(p) {
        for x in v {
            h = mix(h, super::hash_obj(x));
        }
    }
    h
}
pub(super) fn describe(p: CFTypeRef, depth: u32) -> String {
    let Some(v) = values(p) else { return "{()}".into() };
    let parts: Vec<String> = v.iter().map(|x| super::describe_depth(*x, depth + 1)).collect();
    format!("{{{}}}", parts.join(", "))
}
pub(super) fn destroy(p: CFTypeRef) {
    let o = unsafe { Box::from_raw(p as *mut Obj) };
    let items = o.items.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let cbs = o.cbs;
    drop(o);
    for v in items {
        drop_val(&cbs, v);
    }
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    match n {
        "kCFTypeSetCallBacks" => Some(&TYPE_CBS as *const Cbs as u64),
        "CFSetGetTypeID" => Some(cf_set_get_type_id as u64),
        "CFSetCreate" => Some(cf_set_create as u64),
        "CFSetCreateMutable" => Some(cf_set_create_mutable as u64),
        "CFSetCreateCopy" => Some(cf_set_create_copy as u64),
        "CFSetCreateMutableCopy" => Some(cf_set_create_mutable_copy as u64),
        "CFSetGetCount" => Some(cf_set_get_count as u64),
        "CFSetContainsValue" => Some(cf_set_contains_value as u64),
        "CFSetGetValue" => Some(cf_set_get_value as u64),
        "CFSetGetValues" => Some(cf_set_get_values as u64),
        "CFSetAddValue" => Some(cf_set_add_value as u64),
        "CFSetReplaceValue" => Some(cf_set_replace_value as u64),
        "CFSetRemoveValue" => Some(cf_set_remove_value as u64),
        "CFSetRemoveAllValues" => Some(cf_set_remove_all_values as u64),
        "CFSetApplyFunction" => Some(cf_set_apply_function as u64),
        _ => None,
    }
}

pub(super) unsafe extern "C" fn cf_set_get_type_id() -> usize {
    TYPE_SET as usize
}
pub(super) unsafe extern "C" fn cf_set_create(_a: CFTypeRef, values: *const CFTypeRef, n: i64, cbs: *const Cbs) -> CFTypeRef {
    if n < 0 || (n > 0 && values.is_null()) {
        return std::ptr::null();
    }
    let cbs = read_cbs(cbs);
    let mut items = Vec::new();
    for i in 0..n.max(0) as usize {
        let v = *values.add(i);
        if !items.iter().any(|e| same(&cbs, *e, v)) {
            items.push(keep(&cbs, v));
        }
    }
    make(items, cbs, false)
}
pub(super) unsafe extern "C" fn cf_set_create_mutable(_a: CFTypeRef, _cap: i64, cbs: *const Cbs) -> CFTypeRef {
    make(Vec::new(), read_cbs(cbs), true)
}
fn cbs_of(src: CFTypeRef) -> Cbs {
    if super::type_id(src) == TYPE_SET as usize {
        unsafe { (*(src as *const Obj)).cbs }
    } else {
        TYPE_CBS
    }
}
pub(super) unsafe extern "C" fn cf_set_create_copy(a: CFTypeRef, src: CFTypeRef) -> CFTypeRef {
    let Some(v) = values(src) else { return std::ptr::null() };
    let cbs = cbs_of(src);
    cf_set_create(a, v.as_ptr(), v.len() as i64, &cbs)
}
pub(super) unsafe extern "C" fn cf_set_create_mutable_copy(a: CFTypeRef, cap: i64, src: CFTypeRef) -> CFTypeRef {
    let copy = cf_set_create_copy(a, src);
    if copy.is_null() {
        return cf_set_create_mutable(a, cap, &TYPE_CBS);
    }
    let o = unsafe { &*(copy as *const Obj) };
    let items = std::mem::take(&mut *o.items.lock().unwrap_or_else(|e| e.into_inner()));
    let cbs = o.cbs;
    super::release(copy);
    make(items, cbs, true)
}
pub(super) unsafe extern "C" fn cf_set_get_count(p: CFTypeRef) -> i64 {
    with(p, |items, _| items.len() as i64).unwrap_or(0)
}
pub(super) unsafe extern "C" fn cf_set_contains_value(p: CFTypeRef, v: CFTypeRef) -> u8 {
    u8::from(with(p, |items, cbs| items.iter().any(|e| same(cbs, *e, v))).unwrap_or(false))
}
pub(super) unsafe extern "C" fn cf_set_get_value(p: CFTypeRef, v: CFTypeRef) -> CFTypeRef {
    with(p, |items, cbs| items.iter().find(|e| same(cbs, **e, v)).copied().unwrap_or(std::ptr::null())).unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_set_get_values(p: CFTypeRef, out: *mut CFTypeRef) {
    if out.is_null() {
        return;
    }
    let _ = with(p, |items, _| {
        for (i, v) in items.iter().enumerate() {
            *out.add(i) = *v;
        }
    });
}
pub(super) unsafe extern "C" fn cf_set_add_value(p: CFTypeRef, v: CFTypeRef) {
    if !is_mutable(p) {
        return;
    }
    let Some(k) = with(p, |_, cbs| keep(cbs, v)) else { return };
    let placed = with(p, |items, cbs| {
        if items.iter().any(|e| same(cbs, *e, v)) {
            false
        } else {
            items.push(k);
            true
        }
    });
    if placed == Some(false) {
        let _ = with(p, |_, cbs| drop_val(cbs, k));
    }
}
pub(super) unsafe extern "C" fn cf_set_replace_value(p: CFTypeRef, v: CFTypeRef) {
    if !is_mutable(p) {
        return;
    }
    let Some(k) = with(p, |_, cbs| keep(cbs, v)) else { return };
    let replaced = with(p, |items, cbs| {
        if let Some(slot) = items.iter_mut().find(|e| same(cbs, **e, v)) {
            let prev = *slot;
            *slot = k;
            drop_val(cbs, prev);
            true
        } else {
            false
        }
    });
    if replaced != Some(true) {
        let _ = with(p, |_, cbs| drop_val(cbs, k));
    }
}
pub(super) unsafe extern "C" fn cf_set_remove_value(p: CFTypeRef, v: CFTypeRef) {
    if !is_mutable(p) {
        return;
    }
    let removed = with(p, |items, cbs| {
        if let Some(i) = items.iter().position(|e| same(cbs, *e, v)) {
            let old = items.remove(i);
            Some((old, *cbs))
        } else {
            None
        }
    });
    if let Some(Some((old, cbs))) = removed {
        drop_val(&cbs, old);
    }
}
pub(super) unsafe extern "C" fn cf_set_remove_all_values(p: CFTypeRef) {
    if !is_mutable(p) {
        return;
    }
    let removed = with(p, |items, cbs| (std::mem::take(items), *cbs));
    if let Some((items, cbs)) = removed {
        for v in items {
            drop_val(&cbs, v);
        }
    }
}
pub(super) unsafe extern "C" fn cf_set_apply_function(p: CFTypeRef, applier: Option<extern "C" fn(CFTypeRef, *mut std::ffi::c_void)>, ctx: *mut std::ffi::c_void) {
    let Some(f) = applier else { return };
    let Some(items) = values(p) else { return };
    for v in items {
        f(v, ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_contains_equal() {
        let s = unsafe { cf_set_create_mutable(std::ptr::null(), 0, &TYPE_CBS) };
        let a = super::super::string::from_str("a");
        unsafe { cf_set_add_value(s, a) };
        unsafe { cf_set_add_value(s, super::super::string::from_str("a")) };
        assert_eq!(unsafe { cf_set_get_count(s) }, 1);
        assert_eq!(unsafe { cf_set_contains_value(s, a) }, 1);
        assert!(super::super::resolve("_kCFTypeSetCallBacks").is_some());
        super::super::release(s);
        super::super::release(a);
    }
}
