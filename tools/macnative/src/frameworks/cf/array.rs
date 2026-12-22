//! CFArray. A null callbacks pointer keeps values as raw pointers. `kCFTypeArrayCallBacks` retains them.

use super::{alloc_obj, header, is_mutable, mix, release, retain, CFRange, CFTypeRef, NOT_FOUND, TYPE_ARRAY};
use std::sync::Mutex;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Cbs {
    pub version: i64,
    pub retain: Option<extern "C" fn(CFTypeRef, CFTypeRef) -> CFTypeRef>,
    pub release: Option<extern "C" fn(CFTypeRef, CFTypeRef)>,
    pub copy_description: Option<extern "C" fn(CFTypeRef) -> CFTypeRef>,
    pub equal: Option<extern "C" fn(CFTypeRef, CFTypeRef) -> u8>,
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
};

fn read_cbs(p: *const Cbs) -> Cbs {
    if p.is_null() {
        Cbs { version: 0, retain: None, release: None, copy_description: None, equal: None }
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
    if super::type_id(p) != TYPE_ARRAY as usize {
        // An NSArray with storage of its own (a constant literal, a program subclass): read a
        // snapshot. It is immutable to CF, so writes through `with` are never kept.
        let mut items = super::foreign::array_items(p)?;
        return Some(f(&mut items, &TYPE_CBS));
    }
    let o = unsafe { &*(p as *const Obj) };
    let mut items = o.items.lock().unwrap_or_else(|e| e.into_inner());
    Some(f(&mut items, &o.cbs))
}

fn make(items: Vec<CFTypeRef>, cbs: Cbs, mutable: bool) -> CFTypeRef {
    alloc_obj(Obj { _hdr: header(TYPE_ARRAY, false, mutable), items: Mutex::new(items), cbs }) as CFTypeRef
}

pub(super) fn equal(a: CFTypeRef, b: CFTypeRef) -> bool {
    let Some(aa) = values(a) else { return false };
    let Some(bb) = values(b) else { return false };
    aa.len() == bb.len() && aa.iter().zip(bb.iter()).all(|(x, y)| super::equal(*x, *y))
}
pub(crate) fn from_values(vals: &[CFTypeRef]) -> CFTypeRef {
    unsafe { cf_array_create(std::ptr::null(), vals.as_ptr(), vals.len() as i64, &TYPE_CBS) }
}

pub(crate) fn values(p: CFTypeRef) -> Option<Vec<CFTypeRef>> {
    with(p, |items, _| items.clone())
}
pub(super) fn hash(p: CFTypeRef) -> u64 {
    let mut h = 0x84222325u64;
    if let Some(v) = values(p) {
        for x in v {
            h = mix(h, super::hash_obj(x));
        }
    }
    h
}
pub(super) fn describe(p: CFTypeRef, depth: u32) -> String {
    let Some(v) = values(p) else { return "()".into() };
    let parts: Vec<String> = v.iter().map(|x| super::describe_depth(*x, depth + 1)).collect();
    format!("({})", parts.join(", "))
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
        "kCFTypeArrayCallBacks" => Some(&TYPE_CBS as *const Cbs as u64),
        "CFArrayGetTypeID" => Some(cf_array_get_type_id as u64),
        "CFArrayCreate" => Some(cf_array_create as u64),
        "CFArrayCreateMutable" => Some(cf_array_create_mutable as u64),
        "CFArrayCreateCopy" => Some(cf_array_create_copy as u64),
        "CFArrayCreateMutableCopy" => Some(cf_array_create_mutable_copy as u64),
        "CFArrayGetCount" => Some(cf_array_get_count as u64),
        "CFArrayGetValueAtIndex" => Some(cf_array_get_value_at_index as u64),
        "CFArrayGetValues" => Some(cf_array_get_values as u64),
        "CFArrayAppendValue" => Some(cf_array_append_value as u64),
        "CFArrayInsertValueAtIndex" => Some(cf_array_insert_value_at_index as u64),
        "CFArraySetValueAtIndex" => Some(cf_array_set_value_at_index as u64),
        "CFArrayRemoveValueAtIndex" => Some(cf_array_remove_value_at_index as u64),
        "CFArrayRemoveAllValues" => Some(cf_array_remove_all_values as u64),
        "CFArrayContainsValue" => Some(cf_array_contains_value as u64),
        "CFArrayGetFirstIndexOfValue" => Some(cf_array_get_first_index_of_value as u64),
        "CFArrayGetLastIndexOfValue" => Some(cf_array_get_last_index_of_value as u64),
        "CFArrayExchangeValuesAtIndices" => Some(cf_array_exchange as u64),
        "CFArrayAppendArray" => Some(cf_array_append_array as u64),
        "CFArrayApplyFunction" => Some(cf_array_apply_function as u64),
        "CFArrayGetCountOfValue" => Some(cf_array_get_count_of_value as u64),
        "CFArraySortValues" => Some(cf_array_sort_values as u64),
        "CFArrayBSearchValues" => Some(cf_array_bsearch_values as u64),
        "CFArrayReplaceValues" => Some(cf_array_replace_values as u64),
        _ => None,
    }
}

pub(super) unsafe extern "C" fn cf_array_get_type_id() -> usize {
    TYPE_ARRAY as usize
}
pub(super) unsafe extern "C" fn cf_array_create(_a: CFTypeRef, values: *const CFTypeRef, n: i64, cbs: *const Cbs) -> CFTypeRef {
    if n < 0 || (n > 0 && values.is_null()) {
        return std::ptr::null();
    }
    let cbs = read_cbs(cbs);
    let mut items = Vec::with_capacity(n.max(0) as usize);
    for i in 0..n.max(0) as usize {
        items.push(keep(&cbs, *values.add(i)));
    }
    make(items, cbs, false)
}
pub(super) unsafe extern "C" fn cf_array_create_mutable(_a: CFTypeRef, _cap: i64, cbs: *const Cbs) -> CFTypeRef {
    make(Vec::new(), read_cbs(cbs), true)
}
pub(super) unsafe extern "C" fn cf_array_create_copy(a: CFTypeRef, src: CFTypeRef) -> CFTypeRef {
    let Some(v) = values(src) else { return std::ptr::null() };
    let cbs = if super::type_id(src) == TYPE_ARRAY as usize {
        unsafe { (*(src as *const Obj)).cbs }
    } else {
        TYPE_CBS
    };
    let ptrs: Vec<CFTypeRef> = v;
    cf_array_create(a, ptrs.as_ptr(), ptrs.len() as i64, &cbs)
}
pub(super) unsafe extern "C" fn cf_array_create_mutable_copy(a: CFTypeRef, cap: i64, src: CFTypeRef) -> CFTypeRef {
    let copy = cf_array_create_copy(a, src);
    if copy.is_null() {
        return cf_array_create_mutable(a, cap, &TYPE_CBS);
    }
    // Recreate as mutable with the same callbacks by moving values.
    let o = unsafe { &*(copy as *const Obj) };
    let items = std::mem::take(&mut *o.items.lock().unwrap_or_else(|e| e.into_inner()));
    let cbs = o.cbs;
    release(copy);
    make(items, cbs, true)
}
pub(super) unsafe extern "C" fn cf_array_get_count(p: CFTypeRef) -> i64 {
    with(p, |items, _| items.len() as i64).unwrap_or(0)
}

/// Clamp a caller range to the array; `None` when it does not fit.
fn sub_range(len: usize, r: CFRange) -> Option<(usize, usize)> {
    if r.location < 0 || r.length < 0 {
        return None;
    }
    let (s, n) = (r.location as usize, r.length as usize);
    (s <= len && n <= len - s).then_some((s, n))
}

/// Snapshot of the values in `range` (the lock is not held while Mac callbacks run).
fn values_in(p: CFTypeRef, range: CFRange) -> Vec<CFTypeRef> {
    with(p, |items, _| sub_range(items.len(), range).map(|(s, n)| items[s..s + n].to_vec()).unwrap_or_default()).unwrap_or_default()
}

pub(super) unsafe extern "C" fn cf_array_apply_function(p: CFTypeRef, range: CFRange, f: Option<unsafe extern "C" fn(CFTypeRef, *mut std::ffi::c_void)>, ctx: *mut std::ffi::c_void) {
    let Some(f) = f else { return };
    for v in values_in(p, range) {
        unsafe { f(v, ctx) };
    }
}
pub(super) unsafe extern "C" fn cf_array_get_count_of_value(p: CFTypeRef, range: CFRange, v: CFTypeRef) -> i64 {
    with(p, |items, cbs| match sub_range(items.len(), range) {
        Some((s, n)) => items[s..s + n].iter().filter(|x| same(cbs, **x, v)).count() as i64,
        None => 0,
    })
    .unwrap_or(0)
}

type Comparator = unsafe extern "C" fn(CFTypeRef, CFTypeRef, *mut std::ffi::c_void) -> i64;

/// `CFArraySortValues`: stable merge sort with the caller's comparator (-1/0/1).
pub(super) unsafe extern "C" fn cf_array_sort_values(p: CFTypeRef, range: CFRange, cmp: Option<Comparator>, ctx: *mut std::ffi::c_void) {
    let Some(cmp) = cmp else { return };
    if !is_mutable(p) {
        return;
    }
    let mut part = values_in(p, range);
    if part.len() < 2 {
        return;
    }
    merge_sort(&mut part, &mut |a, b| unsafe { cmp(a, b, ctx) } > 0);
    let _ = with(p, |items, _| {
        if let Some((s, n)) = sub_range(items.len(), range) {
            if n == part.len() {
                items[s..s + n].copy_from_slice(&part);
            }
        }
    });
}
/// Stable merge sort that tolerates comparators that are not a total order
/// (std's sort may panic on those, and Mac comparators are not always consistent).
pub(super) fn merge_sort(v: &mut [CFTypeRef], greater: &mut dyn FnMut(CFTypeRef, CFTypeRef) -> bool) {
    if v.len() < 2 {
        return;
    }
    let mid = v.len() / 2;
    merge_sort(&mut v[..mid], greater);
    merge_sort(&mut v[mid..], greater);
    let mut out = Vec::with_capacity(v.len());
    let (mut i, mut j) = (0, mid);
    while i < mid && j < v.len() {
        if greater(v[i], v[j]) {
            out.push(v[j]);
            j += 1;
        } else {
            out.push(v[i]);
            i += 1;
        }
    }
    out.extend_from_slice(&v[i..mid]);
    out.extend_from_slice(&v[j..]);
    v.copy_from_slice(&out);
}
/// `CFArrayBSearchValues`: index where `v` is or would be inserted.
pub(super) unsafe extern "C" fn cf_array_bsearch_values(p: CFTypeRef, range: CFRange, v: CFTypeRef, cmp: Option<Comparator>, ctx: *mut std::ffi::c_void) -> i64 {
    let part = values_in(p, range);
    let Some(cmp) = cmp else { return range.location };
    let (mut lo, mut hi) = (0usize, part.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        if unsafe { cmp(part[mid], v, ctx) } < 0 {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    range.location.max(0) + lo as i64
}
/// `CFArrayReplaceValues(array, range, newValues, newCount)`.
pub(super) unsafe extern "C" fn cf_array_replace_values(p: CFTypeRef, range: CFRange, vals: *const CFTypeRef, n: i64) {
    if !is_mutable(p) || n < 0 || (n > 0 && vals.is_null()) {
        return;
    }
    let new: Vec<CFTypeRef> = (0..n as usize).map(|i| unsafe { *vals.add(i) }).collect();
    let old = with(p, |items, cbs| {
        let (s, k) = sub_range(items.len(), range)?;
        let kept: Vec<CFTypeRef> = new.iter().map(|v| keep(cbs, *v)).collect();
        let gone: Vec<CFTypeRef> = items.splice(s..s + k, kept).collect();
        Some((gone, *cbs))
    });
    if let Some(Some((gone, cbs))) = old {
        for v in gone {
            drop_val(&cbs, v);
        }
    }
}

extern "C" fn free_value(_a: CFTypeRef, v: CFTypeRef) {
    super::libc_free(v as *mut std::ffi::c_void);
}
static FREEING_CBS: Cbs = Cbs { version: 0, retain: None, release: Some(free_value), copy_description: None, equal: None };

/// Immutable array of malloc'd pointers that are freed with the array
/// (`CFStringCreateArrayWithFindResults` hands back `CFRange *` values this way).
pub(super) fn owning_raw_array(vals: Vec<CFTypeRef>) -> CFTypeRef {
    make(vals, FREEING_CBS, false)
}
pub(super) unsafe extern "C" fn cf_array_get_value_at_index(p: CFTypeRef, idx: i64) -> CFTypeRef {
    with(p, |items, _| {
        if idx < 0 || idx as usize >= items.len() {
            std::ptr::null()
        } else {
            items[idx as usize]
        }
    })
    .unwrap_or(std::ptr::null())
}
pub(super) unsafe extern "C" fn cf_array_get_values(p: CFTypeRef, range: CFRange, out: *mut CFTypeRef) {
    if out.is_null() {
        return;
    }
    let _ = with(p, |items, _| {
        if range.location < 0 || range.length < 0 {
            return;
        }
        let s = range.location as usize;
        let n = range.length as usize;
        if s > items.len() || n > items.len() - s {
            return;
        }
        for (i, v) in items[s..s + n].iter().enumerate() {
            *out.add(i) = *v;
        }
    });
}
pub(super) unsafe extern "C" fn cf_array_append_value(p: CFTypeRef, v: CFTypeRef) {
    if !is_mutable(p) {
        return;
    }
    let kept = with(p, |_, cbs| keep(cbs, v));
    if let Some(k) = kept {
        let _ = with(p, |items, _| items.push(k));
    }
}
pub(super) unsafe extern "C" fn cf_array_insert_value_at_index(p: CFTypeRef, idx: i64, v: CFTypeRef) {
    if !is_mutable(p) || idx < 0 {
        return;
    }
    let Some(k) = with(p, |_, cbs| keep(cbs, v)) else { return };
    let _ = with(p, |items, cbs| {
        let i = idx as usize;
        if i <= items.len() {
            items.insert(i, k);
        } else {
            drop_val(cbs, k);
        }
    });
}
pub(super) unsafe extern "C" fn cf_array_set_value_at_index(p: CFTypeRef, idx: i64, v: CFTypeRef) {
    if !is_mutable(p) || idx < 0 {
        return;
    }
    let Some(k) = with(p, |_, cbs| keep(cbs, v)) else { return };
    let old = with(p, |items, cbs| {
        let i = idx as usize;
        if i >= items.len() {
            return Some((k, *cbs));
        }
        let prev = items[i];
        items[i] = k;
        drop_val(cbs, prev);
        None
    });
    if let Some(Some((orphan, cbs))) = old {
        drop_val(&cbs, orphan);
    }
}
pub(super) unsafe extern "C" fn cf_array_remove_value_at_index(p: CFTypeRef, idx: i64) {
    if !is_mutable(p) || idx < 0 {
        return;
    }
    let removed = with(p, |items, cbs| {
        let i = idx as usize;
        if i >= items.len() {
            return None;
        }
        let v = items.remove(i);
        Some((v, *cbs))
    });
    if let Some(Some((v, cbs))) = removed {
        drop_val(&cbs, v);
    }
}
pub(super) unsafe extern "C" fn cf_array_remove_all_values(p: CFTypeRef) {
    if !is_mutable(p) {
        return;
    }
    let removed = with(p, |items, cbs| {
        let v = std::mem::take(items);
        (v, *cbs)
    });
    if let Some((v, cbs)) = removed {
        for x in v {
            drop_val(&cbs, x);
        }
    }
}
pub(super) unsafe extern "C" fn cf_array_contains_value(p: CFTypeRef, range: CFRange, v: CFTypeRef) -> u8 {
    u8::from(cf_array_get_first_index_of_value(p, range, v) != NOT_FOUND)
}
pub(super) unsafe extern "C" fn cf_array_get_first_index_of_value(p: CFTypeRef, range: CFRange, v: CFTypeRef) -> i64 {
    with(p, |items, cbs| index_of(items, cbs, range, v, false)).unwrap_or(NOT_FOUND)
}
pub(super) unsafe extern "C" fn cf_array_get_last_index_of_value(p: CFTypeRef, range: CFRange, v: CFTypeRef) -> i64 {
    with(p, |items, cbs| index_of(items, cbs, range, v, true)).unwrap_or(NOT_FOUND)
}
fn index_of(items: &[CFTypeRef], cbs: &Cbs, range: CFRange, v: CFTypeRef, last: bool) -> i64 {
    if range.location < 0 || range.length < 0 {
        return NOT_FOUND;
    }
    let s = range.location as usize;
    let n = range.length as usize;
    if s > items.len() || n > items.len() - s {
        return NOT_FOUND;
    }
    let window = &items[s..s + n];
    let hit = if last {
        window.iter().rposition(|x| same(cbs, *x, v))
    } else {
        window.iter().position(|x| same(cbs, *x, v))
    };
    hit.map(|i| (s + i) as i64).unwrap_or(NOT_FOUND)
}
pub(super) unsafe extern "C" fn cf_array_exchange(p: CFTypeRef, i: i64, j: i64) {
    if !is_mutable(p) {
        return;
    }
    let _ = with(p, |items, _| {
        if i < 0 || j < 0 {
            return;
        }
        let (i, j) = (i as usize, j as usize);
        if i < items.len() && j < items.len() {
            items.swap(i, j);
        }
    });
}
pub(super) unsafe extern "C" fn cf_array_append_array(p: CFTypeRef, other: CFTypeRef) {
    let Some(extra) = values(other) else { return };
    for v in extra {
        cf_array_append_value(p, v);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_callbacks_retain_and_lookup() {
        assert_eq!(std::mem::size_of::<Cbs>(), 40);
        let s = super::super::string::from_str("a");
        assert_eq!(super::super::retain_count(s), 1);
        let vals = [s];
        let arr = unsafe { cf_array_create(std::ptr::null(), vals.as_ptr(), 1, &TYPE_CBS) };
        assert_eq!(super::super::retain_count(s), 2);
        assert_eq!(unsafe { cf_array_get_count(arr) }, 1);
        assert!(super::super::equal(unsafe { cf_array_get_value_at_index(arr, 0) }, s));
        let m = unsafe { cf_array_create_mutable(std::ptr::null(), 0, &TYPE_CBS) };
        unsafe { cf_array_append_value(m, super::super::string::from_str("b")) };
        assert_eq!(unsafe { cf_array_get_count(m) }, 1);
        assert!(super::super::resolve("_kCFTypeArrayCallBacks").is_some());
        assert!(super::super::resolve("_CFArrayGetCount").is_some());
        super::super::release(arr);
        assert_eq!(super::super::retain_count(s), 1);
        super::super::release(s);
        super::super::release(m);
    }
}
