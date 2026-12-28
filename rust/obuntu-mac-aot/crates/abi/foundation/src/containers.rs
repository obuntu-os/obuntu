//! Ordered and counted sets, tables with weak references, caches, index sets and paths, and
//! sort descriptors.

use crate::collections::{members, nsarray_to_vec, ArrayPayload};
use crate::payload::{get_class, objc_objects_equal, payload_init_if_null, payload_ref};
use crate::strings::NSRange;
use crate::support::*;
use obuntu_abi_objc::runtime::{objc_release, ObjcClass};
use obuntu_abi_objc::weak::{objc_destroyWeak, objc_initWeak, objc_loadWeak};
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::Mutex;

fn hash(o: Id) -> usize {
    if o.is_null() { 0 } else { send(o, "hash", &[]) as usize }
}

// ---------------------------------------------------------------- NSSortDescriptor

#[derive(Default)]
struct Sort {
    key: Option<String>,
    ascending: bool,
    selector: usize,
    comparator: Held,
}
fn sort_of(this: Id) -> (Option<String>, bool, usize, Held) {
    with::<Sort, _>(this, |s| (s.key.clone(), s.ascending, s.selector, s.comparator.clone()))
}
fn set_sort(this: Id, key: Id, ascending: bool, selector: Sel, comparator: Id) -> Id {
    // A block has to be copied off the stack.
    let block = if comparator.is_null() { NIL } else { objc_autorelease(obuntu_abi_objc::blocks::block_copy(comparator)) };
    with::<Sort, _>(this, |s| *s = Sort { key: string(key), ascending, selector: selector as usize, comparator: Held::new(block) });
    this
}
extern "C-unwind" fn sort_init(this: Id, _: Sel, key: Id, ascending: bool) -> Id {
    set_sort(this, key, ascending, std::ptr::null(), NIL)
}
extern "C-unwind" fn sort_init_selector(this: Id, _: Sel, key: Id, ascending: bool, selector: Sel) -> Id {
    set_sort(this, key, ascending, selector, NIL)
}
extern "C-unwind" fn sort_init_comparator(this: Id, _: Sel, key: Id, ascending: bool, comparator: Id) -> Id {
    set_sort(this, key, ascending, std::ptr::null(), comparator)
}
extern "C-unwind" fn sort_make(class: Id, _: Sel, key: Id, ascending: bool) -> Id {
    set_sort(make(class, Sort::default()), key, ascending, std::ptr::null(), NIL)
}
extern "C-unwind" fn sort_make_selector(class: Id, _: Sel, key: Id, ascending: bool, selector: Sel) -> Id {
    set_sort(make(class, Sort::default()), key, ascending, selector, NIL)
}
extern "C-unwind" fn sort_make_comparator(class: Id, _: Sel, key: Id, ascending: bool, comparator: Id) -> Id {
    set_sort(make(class, Sort::default()), key, ascending, std::ptr::null(), comparator)
}
extern "C-unwind" fn sort_key(this: Id, _: Sel) -> Id {
    sort_of(this).0.map_or(NIL, |k| text(&k))
}
extern "C-unwind" fn sort_ascending(this: Id, _: Sel) -> bool {
    sort_of(this).1
}
extern "C-unwind" fn sort_selector(this: Id, _: Sel) -> Sel {
    let (_, _, s, block) = sort_of(this);
    if s == 0 && block.get().is_null() { obuntu_abi_objc::selector::intern_sel("compare:") } else { s as Sel }
}
extern "C-unwind" fn sort_comparator(this: Id, _: Sel) -> Id {
    sort_of(this).3.get()
}
extern "C-unwind" fn sort_compare(this: Id, _: Sel, a: Id, b: Id) -> isize {
    let (key, ascending, selector, block) = sort_of(this);
    let part = |o: Id| match &key {
        Some(k) if !k.is_empty() && k != "self" => send(o, "valueForKeyPath:", &[text(k) as usize]),
        _ => o,
    };
    let (x, y) = (part(a), part(b));
    let order = match (x.is_null(), y.is_null()) {
        (true, true) => 0,
        // Nothing comes before something.
        (true, false) => -1,
        (false, true) => 1,
        _ if !block.get().is_null() => call(block.get(), &[x as u64, y as u64]) as i64 as isize,
        _ => {
            let selector = if selector == 0 { obuntu_abi_objc::selector::intern_sel("compare:") } else { selector as Sel };
            obuntu_abi_objc::runtime::objc_msgSend(x, selector, y as usize, 0, 0, 0) as isize
        }
    };
    if ascending { order.signum() } else { -order.signum() }
}
extern "C-unwind" fn sort_reversed(this: Id, _: Sel) -> Id {
    let (key, ascending, selector, comparator) = sort_of(this);
    make(class("NSSortDescriptor"), Sort { key, ascending: !ascending, selector, comparator })
}
/// Sorts by descriptors, each deciding what those before it leave equal.
fn sorted(mut items: Vec<Id>, by: Id) -> Vec<Id> {
    let by = nsarray_to_vec(by).unwrap_or_default();
    items.sort_by(|&a, &b| by.iter().map(|&d| (send(d, "compareObject:toObject:", &[a as usize, b as usize]) as isize).cmp(&0)).find(|o| o.is_ne()).unwrap_or(std::cmp::Ordering::Equal));
    items
}
extern "C-unwind" fn sorted_array(this: Id, _: Sel, by: Id) -> Id {
    array(sorted(members(this).unwrap_or_default(), by))
}

// ---------------------------------------------------------------- NSOrderedSet and NSCountedSet

/// Objects in order, each once, retained.
fn unique(items: &[Id]) -> Vec<usize> {
    let mut seen: std::collections::HashMap<usize, Vec<Id>> = Default::default();
    let mut out = Vec::with_capacity(items.len());
    for &o in items.iter().filter(|o| !o.is_null()) {
        let alike = seen.entry(hash(o)).or_default();
        if !alike.iter().any(|&x| objc_objects_equal(x, o)) {
            alike.push(o);
            out.push(objc_retain(o) as usize);
        }
    }
    out
}
fn new_set(class: Id, items: &[Id]) -> Id {
    objc_autorelease(crate::payload::alloc_with_payload(class as *const ObjcClass, ArrayPayload(Mutex::new(unique(items).into()))))
}
fn put(this: Id, items: &[Id]) -> Id {
    if let Some(a) = unsafe { payload_init_if_null::<ArrayPayload>(this) } {
        let old = std::mem::replace(&mut *a.0.lock().unwrap(), unique(items).into());
        old.into_iter().for_each(|o| objc_release(o as Id));
    }
    this
}
extern "C-unwind" fn os_empty(class: Id, _: Sel) -> Id {
    new_set(class, &[])
}
extern "C-unwind" fn os_one(class: Id, _: Sel, o: Id) -> Id {
    new_set(class, &[o])
}
extern "C-unwind" fn os_from(class: Id, _: Sel, all: Id) -> Id {
    new_set(class, &members(all).unwrap_or_default())
}
extern "C-unwind" fn os_init(this: Id, _: Sel) -> Id {
    put(this, &[])
}
extern "C-unwind" fn os_init_with(this: Id, _: Sel, all: Id) -> Id {
    put(this, &members(all).unwrap_or_default())
}
extern "C-unwind" fn os_init_one(this: Id, _: Sel, o: Id) -> Id {
    put(this, &[o])
}
extern "C-unwind" fn os_init_counted(this: Id, _: Sel, objects: *const Id, count: usize) -> Id {
    put(this, if count == 0 { &[] } else { unsafe { std::slice::from_raw_parts(objects, count) } })
}
extern "C-unwind" fn os_array(this: Id, _: Sel) -> Id {
    array(members(this).unwrap_or_default())
}
extern "C-unwind" fn os_set(this: Id, _: Sel) -> Id {
    send(class("NSSet"), "setWithArray:", &[os_array(this, std::ptr::null()) as usize])
}
extern "C-unwind" fn os_copy(this: Id, _: Sel, _zone: usize) -> Id {
    objc_retain(new_set(class("NSOrderedSet"), &members(this).unwrap_or_default()))
}
extern "C-unwind" fn os_mutable_copy(this: Id, _: Sel, _zone: usize) -> Id {
    objc_retain(new_set(class("NSMutableOrderedSet"), &members(this).unwrap_or_default()))
}
extern "C-unwind" fn os_equal(this: Id, _: Sel, other: Id) -> bool {
    this == other || is_a(other, "NSOrderedSet") && {
        let (a, b) = (members(this).unwrap_or_default(), members(other).unwrap_or_default());
        a.len() == b.len() && a.iter().zip(&b).all(|(&x, &y)| objc_objects_equal(x, y))
    }
}
extern "C-unwind" fn os_reversed(this: Id, _: Sel) -> Id {
    let mut v = members(this).unwrap_or_default();
    v.reverse();
    new_set(class("NSOrderedSet"), &v)
}
extern "C-unwind" fn os_objects_at(this: Id, _: Sel, indexes: Id) -> Id {
    let v = members(this).unwrap_or_default();
    array(indexes_of(indexes).into_iter().filter_map(|i| v.get(i).copied()).collect())
}
extern "C-unwind" fn os_add(this: Id, _: Sel, o: Id) {
    if !o.is_null() && !asks(this, "containsObject:", &[o as usize]) {
        put_at(this, usize::MAX, o);
    }
}
fn put_at(this: Id, at: usize, o: Id) {
    if let Some(a) = unsafe { payload_ref::<ArrayPayload>(this) } {
        let mut v = a.0.lock().unwrap();
        let at = at.min(v.len());
        v.insert(at, objc_retain(o) as usize);
    }
}
extern "C-unwind" fn os_insert(this: Id, _: Sel, o: Id, at: usize) {
    if !o.is_null() && !asks(this, "containsObject:", &[o as usize]) {
        put_at(this, at, o);
    }
}
extern "C-unwind" fn os_add_all(this: Id, s: Sel, all: Id) {
    members(all).unwrap_or_default().into_iter().for_each(|o| os_add(this, s, o));
}
extern "C-unwind" fn os_minus(this: Id, _: Sel, all: Id) {
    let gone = members(all).unwrap_or_default();
    let kept: Vec<Id> = members(this).unwrap_or_default().into_iter().filter(|&o| !gone.iter().any(|&g| objc_objects_equal(g, o))).collect();
    put(this, &kept);
}
extern "C-unwind" fn os_intersect(this: Id, _: Sel, all: Id) {
    let other = members(all).unwrap_or_default();
    let kept: Vec<Id> = members(this).unwrap_or_default().into_iter().filter(|&o| other.iter().any(|&g| objc_objects_equal(g, o))).collect();
    put(this, &kept);
}
fn subset(a: Id, b: Id) -> bool {
    let all = members(b).unwrap_or_default();
    members(a).unwrap_or_default().into_iter().all(|x| all.iter().any(|&y| objc_objects_equal(x, y)))
}
extern "C-unwind" fn is_subset(this: Id, _: Sel, other: Id) -> bool {
    subset(this, other)
}
extern "C-unwind" fn intersects(this: Id, _: Sel, other: Id) -> bool {
    let all = members(other).unwrap_or_default();
    members(this).unwrap_or_default().into_iter().any(|x| all.iter().any(|&y| objc_objects_equal(x, y)))
}
extern "C-unwind" fn os_replace(this: Id, _: Sel, at: usize, o: Id) {
    let mut v = members(this).unwrap_or_default();
    if at < v.len() {
        v[at] = o;
        put(this, &v);
    }
}
extern "C-unwind" fn os_move(this: Id, _: Sel, indexes: Id, to: usize) {
    let (mut v, from) = (members(this).unwrap_or_default(), indexes_of(indexes));
    let moved: Vec<Id> = from.iter().filter_map(|&i| v.get(i).copied()).collect();
    for &i in from.iter().rev() {
        if i < v.len() {
            v.remove(i);
        }
    }
    let to = to.min(v.len());
    v.splice(to..to, moved);
    put(this, &v);
}
extern "C-unwind" fn os_sort(this: Id, _: Sel, comparator: Id) {
    let mut v = members(this).unwrap_or_default();
    v.sort_by(|&a, &b| (call(comparator, &[a as u64, b as u64]) as i64).cmp(&0));
    put(this, &v);
}

/// How often each object is in a counted set.
#[derive(Default)]
struct Counts(Vec<(Held, usize)>);
fn counts<R>(this: Id, f: impl FnOnce(&mut Vec<(Held, usize)>) -> R) -> R {
    with::<Counts, _>(this, |c| f(&mut c.0))
}
extern "C-unwind" fn cs_init_with(this: Id, s: Sel, all: Id) -> Id {
    members(all).unwrap_or_default().into_iter().for_each(|o| cs_add(this, s, o));
    this
}
extern "C-unwind" fn cs_from(class: Id, s: Sel, all: Id) -> Id {
    cs_init_with(make(class, Counts::default()), s, all)
}
extern "C-unwind" fn cs_add(this: Id, _: Sel, o: Id) {
    // Asking objects whether they are equal must not happen with the lock held.
    let known = counts(this, |c| c.iter().map(|(h, _)| h.clone()).collect::<Vec<_>>());
    let at = known.iter().position(|h| objc_objects_equal(h.get(), o));
    counts(this, |c| match at {
        Some(i) => c[i].1 += 1,
        None => c.push((Held::new(o), 1)),
    });
}
extern "C-unwind" fn cs_remove(this: Id, _: Sel, o: Id) {
    let known = counts(this, |c| c.iter().map(|(h, _)| h.clone()).collect::<Vec<_>>());
    if let Some(i) = known.iter().position(|h| objc_objects_equal(h.get(), o)) {
        counts(this, |c| {
            c[i].1 -= 1;
            if c[i].1 == 0 {
                c.remove(i);
            }
        });
    }
}
extern "C-unwind" fn cs_count_of(this: Id, _: Sel, o: Id) -> usize {
    let known = counts(this, |c| c.iter().map(|(h, n)| (h.clone(), *n)).collect::<Vec<_>>());
    known.iter().find(|(h, _)| objc_objects_equal(h.get(), o)).map_or(0, |(_, n)| *n)
}
extern "C-unwind" fn cs_count(this: Id, _: Sel) -> usize {
    counts(this, |c| c.len())
}
extern "C-unwind" fn cs_all(this: Id, _: Sel) -> Id {
    array(counts(this, |c| c.iter().map(|(h, _)| h.get()).collect()))
}
extern "C-unwind" fn cs_contains(this: Id, s: Sel, o: Id) -> bool {
    cs_count_of(this, s, o) > 0
}
extern "C-unwind" fn cs_clear(this: Id, _: Sel) {
    counts(this, |c| std::mem::take(c));
}

// ---------------------------------------------------------------- NSHashTable, NSMapTable, NSPointerArray

/// An entry of a table: held, held weakly, or just a pointer (`NSPointerFunctionsOptions`).
enum Slot {
    Strong(Held),
    /// The runtime clears what the box holds when the object goes.
    Weak(Box<usize>),
    Plain(usize),
}
/// How a table holds and compares its entries.
#[derive(Clone, Copy, Default)]
struct Manner(usize);
impl Manner {
    fn is_weak(self) -> bool {
        self.0 & 0xff == 5 || self.0 & 0xff == 1
    }
    fn hold(self, o: Id) -> Slot {
        const OPAQUE: usize = 2;
        const COPY_IN: usize = 1 << 16;
        if self.is_weak() {
            let mut b = Box::new(0usize);
            objc_initWeak(&mut *b as *mut usize as *mut Id, o);
            Slot::Weak(b)
        } else if self.0 & 0xff == OPAQUE {
            Slot::Plain(o as usize)
        } else if self.0 & COPY_IN != 0 {
            Slot::Strong(Held::new(objc_autorelease(send(o, "copy", &[]))))
        } else {
            Slot::Strong(Held::new(o))
        }
    }
    fn same(self, a: Id, b: Id) -> bool {
        const POINTER_PERSONALITY: usize = 2 << 8;
        const OPAQUE_PERSONALITY: usize = 1 << 8;
        a == b || self.0 & (POINTER_PERSONALITY | OPAQUE_PERSONALITY) == 0 && self.0 & 0xff != 2 && objc_objects_equal(a, b)
    }
}
impl Slot {
    /// The object, or nil once a weak one has gone.
    fn get(&self) -> Id {
        match self {
            Slot::Strong(h) => h.get(),
            Slot::Weak(b) => objc_loadWeak(&**b as *const usize as *mut Id),
            Slot::Plain(p) => *p as Id,
        }
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        if let Slot::Weak(b) = self {
            objc_destroyWeak(&mut **b as *mut usize as *mut Id);
        }
    }
}

#[derive(Default)]
struct Table {
    keys: Manner,
    values: Manner,
    entries: Vec<(Slot, Slot)>,
}
fn table<R>(this: Id, f: impl FnOnce(&mut Table) -> R) -> R {
    with::<Table, _>(this, f)
}
/// The living entries. Those whose weak half has gone are thrown out.
fn entries(this: Id) -> Vec<(Id, Id)> {
    table(this, |t| {
        t.entries.retain(|(k, v)| !(k.get().is_null() || matches!(v, Slot::Weak(_)) && v.get().is_null()));
        t.entries.iter().map(|(k, v)| (k.get(), v.get())).collect()
    })
}
fn find(this: Id, key: Id) -> Option<usize> {
    let keys = table(this, |t| t.keys);
    entries(this).iter().position(|&(k, _)| keys.same(k, key))
}
fn store(this: Id, key: Id, value: Id) {
    let at = find(this, key);
    table(this, |t| {
        let (k, v) = (t.keys, t.values);
        match at {
            Some(i) => t.entries[i].1 = v.hold(value),
            None => t.entries.push((k.hold(key), v.hold(value))),
        }
    });
}
fn erase(this: Id, key: Id) {
    if let Some(i) = find(this, key) {
        drop(table(this, |t| t.entries.remove(i)));
    }
}
fn new_table(class: Id, keys: usize, values: usize) -> Id {
    make(class, Table { keys: Manner(keys), values: Manner(values), entries: Vec::new() })
}
const WEAK: usize = 5;
const POINTERS: usize = 2 << 8;
extern "C-unwind" fn mt_make(class: Id, _: Sel, keys: usize, values: usize) -> Id {
    new_table(class, keys, values)
}
extern "C-unwind" fn mt_init(this: Id, _: Sel, keys: usize, values: usize, _capacity: usize) -> Id {
    table(this, |t| *t = Table { keys: Manner(keys), values: Manner(values), entries: Vec::new() });
    this
}
extern "C-unwind" fn mt_with<const K: usize, const V: usize>(class: Id, _: Sel) -> Id {
    new_table(class, K, V)
}
extern "C-unwind" fn mt_object(this: Id, _: Sel, key: Id) -> Id {
    find(this, key).map_or(NIL, |i| table(this, |t| t.entries[i].1.get()))
}
extern "C-unwind" fn mt_set(this: Id, _: Sel, value: Id, key: Id) {
    if value.is_null() { erase(this, key) } else { store(this, key, value) }
}
extern "C-unwind" fn mt_remove(this: Id, _: Sel, key: Id) {
    erase(this, key);
}
extern "C-unwind" fn t_count(this: Id, _: Sel) -> usize {
    entries(this).len()
}
extern "C-unwind" fn t_clear(this: Id, _: Sel) {
    drop(table(this, |t| std::mem::take(&mut t.entries)));
}
fn enumerator(items: Vec<Id>) -> Id {
    send(array(items), "objectEnumerator", &[])
}
extern "C-unwind" fn mt_keys(this: Id, _: Sel) -> Id {
    enumerator(entries(this).into_iter().map(|e| e.0).collect())
}
extern "C-unwind" fn mt_values(this: Id, _: Sel) -> Id {
    enumerator(entries(this).into_iter().map(|e| e.1).collect())
}
extern "C-unwind" fn mt_dictionary(this: Id, _: Sel) -> Id {
    objc_autorelease(crate::collections::nsdict_from_pairs(entries(this)))
}
extern "C-unwind" fn ht_make(class: Id, _: Sel, options: usize) -> Id {
    new_table(class, options, 2)
}
extern "C-unwind" fn ht_weak(class: Id, _: Sel) -> Id {
    new_table(class, WEAK, 2)
}
extern "C-unwind" fn ht_init(this: Id, s: Sel, options: usize, _capacity: usize) -> Id {
    mt_init(this, s, options, 2, 0)
}
extern "C-unwind" fn ht_add(this: Id, _: Sel, o: Id) {
    store(this, o, NIL);
}
extern "C-unwind" fn ht_member(this: Id, _: Sel, o: Id) -> Id {
    find(this, o).map_or(NIL, |i| table(this, |t| t.entries[i].0.get()))
}
extern "C-unwind" fn ht_contains(this: Id, _: Sel, o: Id) -> bool {
    find(this, o).is_some()
}
extern "C-unwind" fn ht_all(this: Id, _: Sel) -> Id {
    array(entries(this).into_iter().map(|e| e.0).collect())
}
extern "C-unwind" fn ht_any(this: Id, _: Sel) -> Id {
    entries(this).first().map_or(NIL, |e| e.0)
}
extern "C-unwind" fn ht_set(this: Id, s: Sel) -> Id {
    send(class("NSSet"), "setWithArray:", &[ht_all(this, s) as usize])
}
/// `for (x in table)`: the keys, from an array that lasts as long as the pool.
extern "C-unwind" fn t_fast(this: Id, s: Sel, state: *mut u64, buffer: *mut Id, room: usize) -> usize {
    const ARRAY: usize = 4;
    let state_words = unsafe { std::slice::from_raw_parts_mut(state, 8) };
    if state_words[0] == 0 {
        state_words[ARRAY] = ht_all(this, s) as u64;
    }
    let all = nsarray_to_vec(state_words[ARRAY] as Id).unwrap_or_default();
    let done = state_words[0] as usize;
    let n = room.min(all.len() - done.min(all.len()));
    unsafe { std::ptr::copy_nonoverlapping(all[done.min(all.len())..].as_ptr(), buffer, n) };
    state_words[0] = (done + n).max(1) as u64;
    state_words[1] = buffer as u64;
    // Nothing changes while the copy is gone through.
    state_words[2] = &state_words[3] as *const u64 as u64;
    if all.is_empty() { 0 } else { n }
}

#[derive(Default)]
struct Pointers {
    manner: Manner,
    items: Vec<Slot>,
}
fn pointers<R>(this: Id, f: impl FnOnce(&mut Pointers) -> R) -> R {
    with::<Pointers, _>(this, f)
}
extern "C-unwind" fn pa_make(class: Id, _: Sel, options: usize) -> Id {
    make(class, Pointers { manner: Manner(options), items: Vec::new() })
}
extern "C-unwind" fn pa_weak(class: Id, s: Sel) -> Id {
    pa_make(class, s, WEAK)
}
extern "C-unwind" fn pa_strong(class: Id, s: Sel) -> Id {
    pa_make(class, s, 0)
}
extern "C-unwind" fn pa_init(this: Id, _: Sel, options: usize) -> Id {
    pointers(this, |p| p.manner = Manner(options));
    this
}
extern "C-unwind" fn pa_count(this: Id, _: Sel) -> usize {
    pointers(this, |p| p.items.len())
}
extern "C-unwind" fn pa_at(this: Id, _: Sel, i: usize) -> Id {
    pointers(this, |p| p.items.get(i).map_or(NIL, Slot::get))
}
extern "C-unwind" fn pa_add(this: Id, _: Sel, o: Id) {
    pointers(this, |p| p.items.push(p.manner.hold(o)));
}
extern "C-unwind" fn pa_insert(this: Id, _: Sel, o: Id, at: usize) {
    pointers(this, |p| p.items.insert(at.min(p.items.len()), p.manner.hold(o)));
}
extern "C-unwind" fn pa_replace(this: Id, _: Sel, at: usize, o: Id) {
    pointers(this, |p| {
        if at < p.items.len() {
            p.items[at] = p.manner.hold(o);
        }
    });
}
extern "C-unwind" fn pa_remove(this: Id, _: Sel, at: usize) {
    drop(pointers(this, |p| (at < p.items.len()).then(|| p.items.remove(at))));
}
extern "C-unwind" fn pa_compact(this: Id, _: Sel) {
    pointers(this, |p| p.items.retain(|s| !s.get().is_null()));
}
extern "C-unwind" fn pa_all(this: Id, _: Sel) -> Id {
    array(pointers(this, |p| p.items.iter().map(Slot::get).filter(|o| !o.is_null()).collect()))
}

// ---------------------------------------------------------------- NSCache

#[derive(Default)]
struct Cache {
    /// Oldest use first.
    entries: Vec<(Held, Held, usize)>,
    count_limit: usize,
    cost_limit: usize,
    name: Option<String>,
    delegate: usize,
}
fn cache_find(this: Id, key: Id) -> Option<usize> {
    let keys = with::<Cache, _>(this, |c| c.entries.iter().map(|e| e.0.clone()).collect::<Vec<_>>());
    keys.iter().position(|k| objc_objects_equal(k.get(), key))
}
extern "C-unwind" fn nc_object(this: Id, _: Sel, key: Id) -> Id {
    let Some(i) = cache_find(this, key) else { return NIL };
    with::<Cache, _>(this, |c| {
        let e = c.entries.remove(i.min(c.entries.len() - 1));
        let v = objc_autorelease(objc_retain(e.1.get()));
        c.entries.push(e);
        v
    })
}
extern "C-unwind" fn nc_set_cost(this: Id, s: Sel, value: Id, key: Id, cost: usize) {
    nc_remove(this, s, key);
    let (gone, delegate) = with::<Cache, _>(this, |c| {
        c.entries.push((Held::new(key), Held::new(value), cost));
        let mut gone = Vec::new();
        let total = |c: &Cache| c.entries.iter().map(|e| e.2).sum::<usize>();
        while c.entries.len() > 1 && (c.count_limit > 0 && c.entries.len() > c.count_limit || c.cost_limit > 0 && total(c) > c.cost_limit) {
            gone.push(c.entries.remove(0));
        }
        (gone, c.delegate as Id)
    });
    for (_, v, _) in gone.iter().filter(|_| responds(delegate, "cache:willEvictObject:")) {
        send(delegate, "cache:willEvictObject:", &[this as usize, v.get() as usize]);
    }
}
extern "C-unwind" fn nc_set(this: Id, s: Sel, value: Id, key: Id) {
    nc_set_cost(this, s, value, key, 0);
}
extern "C-unwind" fn nc_remove(this: Id, _: Sel, key: Id) {
    if let Some(i) = cache_find(this, key) {
        drop(with::<Cache, _>(this, |c| (i < c.entries.len()).then(|| c.entries.remove(i))));
    }
}
extern "C-unwind" fn nc_clear(this: Id, _: Sel) {
    drop(with::<Cache, _>(this, |c| std::mem::take(&mut c.entries)));
}
extern "C-unwind" fn nc_count_limit(this: Id, _: Sel) -> usize {
    with::<Cache, _>(this, |c| c.count_limit)
}
extern "C-unwind" fn nc_set_count_limit(this: Id, _: Sel, v: usize) {
    with::<Cache, _>(this, |c| c.count_limit = v);
}
extern "C-unwind" fn nc_cost_limit(this: Id, _: Sel) -> usize {
    with::<Cache, _>(this, |c| c.cost_limit)
}
extern "C-unwind" fn nc_set_cost_limit(this: Id, _: Sel, v: usize) {
    with::<Cache, _>(this, |c| c.cost_limit = v);
}
extern "C-unwind" fn nc_name(this: Id, _: Sel) -> Id {
    with::<Cache, _>(this, |c| c.name.clone()).map_or(NIL, |n| text(&n))
}
extern "C-unwind" fn nc_set_name(this: Id, _: Sel, v: Id) {
    with::<Cache, _>(this, |c| c.name = string(v));
}
extern "C-unwind" fn nc_delegate(this: Id, _: Sel) -> Id {
    with::<Cache, _>(this, |c| c.delegate as Id)
}
extern "C-unwind" fn nc_set_delegate(this: Id, _: Sel, v: Id) {
    with::<Cache, _>(this, |c| c.delegate = v as usize);
}

// ---------------------------------------------------------------- NSIndexSet

/// Runs of indexes: start → end (exclusive). They never touch.
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Indexes(BTreeMap<usize, usize>);
impl Indexes {
    pub fn insert(&mut self, from: usize, to: usize) {
        if from >= to {
            return;
        }
        let (mut a, mut b) = (from, to);
        while let Some((&s, &e)) = self.0.range(..=b).next_back().filter(|(_, e)| **e >= a) {
            self.0.remove(&s);
            (a, b) = (a.min(s), b.max(e));
        }
        self.0.insert(a, b);
    }
    pub fn remove(&mut self, from: usize, to: usize) {
        while let Some((&s, &e)) = self.0.range(..to).next_back().filter(|(_, e)| **e > from && from < to) {
            self.0.remove(&s);
            if s < from {
                self.0.insert(s, from);
            }
            if e > to {
                self.0.insert(to, e);
            }
            if s <= from {
                break;
            }
        }
    }
    /// Whether every index of a range is in.
    pub fn contains(&self, from: usize, to: usize) -> bool {
        self.0.range(..=from).next_back().is_some_and(|(_, &e)| e >= to)
    }
    pub fn count(&self) -> usize {
        self.0.iter().map(|(s, e)| e - s).sum()
    }
    pub fn ranges(&self) -> impl DoubleEndedIterator<Item = (usize, usize)> + '_ {
        self.0.iter().map(|(&s, &e)| (s, e))
    }
    pub fn all(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        self.ranges().flat_map(|(s, e)| s..e)
    }
    /// The first index at or after `i`.
    pub fn at_or_after(&self, i: usize) -> Option<usize> {
        if self.contains(i, i + 1) { Some(i) } else { self.0.range(i..).next().map(|(&s, _)| s) }
    }
    /// The last index at or before `i`.
    pub fn at_or_before(&self, i: usize) -> Option<usize> {
        self.0.range(..=i).next_back().map(|(_, &e)| i.min(e - 1))
    }
    /// Moves the indexes from `at` on, making room or closing it.
    fn shift(&mut self, at: usize, by: isize) {
        if by < 0 {
            self.remove(at.saturating_sub(by.unsigned_abs()), at);
        }
        let old = std::mem::take(&mut self.0);
        for (s, e) in old {
            if s < at {
                self.insert(s, e.min(at));
            }
            if e > at {
                self.insert(s.max(at).wrapping_add_signed(by), e.wrapping_add_signed(by));
            }
        }
    }
}
/// The indexes of an `NSIndexSet`.
pub fn index_set(o: *mut c_void) -> Indexes {
    if is_a(o, "NSIndexSet") { with::<Indexes, _>(o, |i| i.clone()) } else { Indexes::default() }
}
/// Reads or changes the indexes of an `NSIndexSet` in place.
pub fn with_indexes<R>(o: *mut c_void, f: impl FnOnce(&mut Indexes) -> R) -> R {
    with::<Indexes, _>(o, f)
}
/// A new autoreleased `NSIndexSet`.
pub fn new_index_set(i: Indexes) -> *mut c_void {
    make(class("NSIndexSet"), i)
}
fn indexes_of(o: Id) -> Vec<usize> {
    index_set(o).all().collect()
}
fn range(from: usize, length: usize) -> Indexes {
    let mut i = Indexes::default();
    i.insert(from, from.saturating_add(length));
    i
}
fn index(i: Option<usize>) -> usize {
    i.unwrap_or(NOT_FOUND)
}
extern "C-unwind" fn is_empty_set(class: Id, _: Sel) -> Id {
    make(class, Indexes::default())
}
extern "C-unwind" fn is_one(class: Id, _: Sel, i: usize) -> Id {
    make(class, range(i, 1))
}
extern "C-unwind" fn is_range(class: Id, _: Sel, r: NSRange) -> Id {
    make(class, range(r.location, r.length))
}
extern "C-unwind" fn is_init_one(this: Id, _: Sel, i: usize) -> Id {
    with::<Indexes, _>(this, |s| *s = range(i, 1));
    this
}
extern "C-unwind" fn is_init_range(this: Id, _: Sel, r: NSRange) -> Id {
    with::<Indexes, _>(this, |s| *s = range(r.location, r.length));
    this
}
extern "C-unwind" fn is_init_set(this: Id, _: Sel, other: Id) -> Id {
    let i = index_set(other);
    with::<Indexes, _>(this, |s| *s = i);
    this
}
extern "C-unwind" fn is_count(this: Id, _: Sel) -> usize {
    index_set(this).count()
}
extern "C-unwind" fn is_first(this: Id, _: Sel) -> usize {
    index(index_set(this).at_or_after(0))
}
extern "C-unwind" fn is_last(this: Id, _: Sel) -> usize {
    index(index_set(this).at_or_before(usize::MAX - 1))
}
extern "C-unwind" fn is_greater(this: Id, _: Sel, i: usize) -> usize {
    index(index_set(this).at_or_after(i.saturating_add(1)))
}
extern "C-unwind" fn is_greater_or(this: Id, _: Sel, i: usize) -> usize {
    index(index_set(this).at_or_after(i))
}
extern "C-unwind" fn is_less(this: Id, _: Sel, i: usize) -> usize {
    index(i.checked_sub(1).and_then(|i| index_set(this).at_or_before(i)))
}
extern "C-unwind" fn is_less_or(this: Id, _: Sel, i: usize) -> usize {
    index(index_set(this).at_or_before(i))
}
extern "C-unwind" fn is_contains(this: Id, _: Sel, i: usize) -> bool {
    index_set(this).contains(i, i.saturating_add(1))
}
extern "C-unwind" fn is_contains_range(this: Id, _: Sel, r: NSRange) -> bool {
    r.length > 0 && index_set(this).contains(r.location, r.location + r.length)
}
extern "C-unwind" fn is_contains_set(this: Id, _: Sel, other: Id) -> bool {
    let own = index_set(this);
    index_set(other).ranges().all(|(s, e)| own.contains(s, e))
}
extern "C-unwind" fn is_intersects(this: Id, _: Sel, r: NSRange) -> bool {
    index_set(this).at_or_after(r.location).is_some_and(|i| i < r.location + r.length)
}
extern "C-unwind" fn is_count_in(this: Id, _: Sel, r: NSRange) -> usize {
    let (a, b) = (r.location, r.location + r.length);
    index_set(this).ranges().map(|(s, e)| e.min(b).saturating_sub(s.max(a))).sum()
}
extern "C-unwind" fn is_equal(this: Id, _: Sel, other: Id) -> bool {
    this == other || is_a(other, "NSIndexSet") && index_set(this) == index_set(other)
}
extern "C-unwind" fn is_hash(this: Id, _: Sel) -> usize {
    index_set(this).ranges().fold(7, |h, (s, e)| h.wrapping_mul(31).wrapping_add(s ^ e << 16))
}
extern "C-unwind" fn is_copy(this: Id, _: Sel, _zone: usize) -> Id {
    objc_retain(new_index_set(index_set(this)))
}
extern "C-unwind" fn is_mutable_copy(this: Id, _: Sel, _zone: usize) -> Id {
    objc_retain(make(class("NSMutableIndexSet"), index_set(this)))
}
extern "C-unwind" fn is_description(this: Id, _: Sel) -> Id {
    let i = index_set(this);
    let ranges: Vec<String> = i.ranges().map(|(s, e)| if e == s + 1 { s.to_string() } else { format!("{s}-{}", e - 1) }).collect();
    text(&format!("<NSIndexSet: {this:p}>[number of indexes: {} (in {} ranges), indexes: ({})]", i.count(), ranges.len(), ranges.join(" ")))
}
/// `NSEnumerationReverse`.
const REVERSE: usize = 2;
fn each(items: Vec<(usize, usize)>, options: usize, mut f: impl FnMut((usize, usize), *mut bool) -> bool) {
    let mut stop = false;
    let mut visit = |i| {
        let more = f(i, &mut stop);
        more && !stop
    };
    if options & REVERSE != 0 { items.into_iter().rev().all(&mut visit) } else { items.into_iter().all(&mut visit) };
}
fn enumerate(this: Id, within: NSRange, options: usize, block: Id) {
    let all = index_set(this).all().filter(|i| (within.location..within.location.saturating_add(within.length)).contains(i)).map(|i| (i, 0)).collect();
    each(all, options, |(i, _), stop| {
        call(block, &[i as u64, stop as u64]);
        true
    });
}
const EVERYTHING: NSRange = NSRange { location: 0, length: usize::MAX };
extern "C-unwind" fn is_enumerate(this: Id, _: Sel, block: Id) {
    enumerate(this, EVERYTHING, 0, block);
}
extern "C-unwind" fn is_enumerate_options(this: Id, _: Sel, options: usize, block: Id) {
    enumerate(this, EVERYTHING, options, block);
}
extern "C-unwind" fn is_enumerate_in(this: Id, _: Sel, within: NSRange, options: usize, block: Id) {
    enumerate(this, within, options, block);
}
fn enumerate_ranges(this: Id, within: NSRange, options: usize, block: Id) {
    let (a, b) = (within.location, within.location.saturating_add(within.length));
    let all = index_set(this).ranges().map(|(s, e)| (s.max(a), e.min(b))).filter(|(s, e)| s < e).collect();
    each(all, options, |(s, e), stop| {
        call(block, &[s as u64, (e - s) as u64, stop as u64]);
        true
    });
}
extern "C-unwind" fn is_ranges(this: Id, _: Sel, block: Id) {
    enumerate_ranges(this, EVERYTHING, 0, block);
}
extern "C-unwind" fn is_ranges_in(this: Id, _: Sel, within: NSRange, options: usize, block: Id) {
    enumerate_ranges(this, within, options, block);
}
extern "C-unwind" fn is_passing(this: Id, _: Sel, block: Id) -> Id {
    let mut out = Indexes::default();
    each(index_set(this).all().map(|i| (i, 0)).collect(), 0, |(i, _), stop| {
        if call(block, &[i as u64, stop as u64]) & 0xff != 0 {
            out.insert(i, i + 1);
        }
        true
    });
    new_index_set(out)
}
extern "C-unwind" fn is_first_passing(this: Id, _: Sel, block: Id) -> usize {
    let mut found = None;
    each(index_set(this).all().map(|i| (i, 0)).collect(), 0, |(i, _), stop| {
        if call(block, &[i as u64, stop as u64]) & 0xff != 0 {
            found = Some(i);
        }
        found.is_none()
    });
    index(found)
}
/// Copies indexes to a buffer, moving the range on past them.
extern "C-unwind" fn is_get(this: Id, _: Sel, buffer: *mut usize, most: usize, within: *mut NSRange) -> usize {
    let r = if within.is_null() { EVERYTHING } else { unsafe { NSRange { location: (*within).location, length: (*within).length } } };
    let end = r.location.saturating_add(r.length);
    let own = index_set(this);
    let taken: Vec<usize> = own.all().filter(|i| (r.location..end).contains(i)).take(most).collect();
    unsafe {
        std::ptr::copy_nonoverlapping(taken.as_ptr(), buffer, taken.len());
        if !within.is_null() {
            let from = taken.last().map_or(end, |l| l + 1);
            *within = NSRange { location: from, length: end - from };
        }
    }
    taken.len()
}
fn edit(this: Id, f: impl FnOnce(&mut Indexes)) {
    with::<Indexes, _>(this, f);
}
extern "C-unwind" fn mi_add(this: Id, _: Sel, i: usize) {
    edit(this, |s| s.insert(i, i + 1));
}
extern "C-unwind" fn mi_add_range(this: Id, _: Sel, r: NSRange) {
    edit(this, |s| s.insert(r.location, r.location + r.length));
}
extern "C-unwind" fn mi_add_set(this: Id, _: Sel, other: Id) {
    let o = index_set(other);
    edit(this, |s| o.ranges().for_each(|(a, b)| s.insert(a, b)));
}
extern "C-unwind" fn mi_remove(this: Id, _: Sel, i: usize) {
    edit(this, |s| s.remove(i, i + 1));
}
extern "C-unwind" fn mi_remove_range(this: Id, _: Sel, r: NSRange) {
    edit(this, |s| s.remove(r.location, r.location + r.length));
}
extern "C-unwind" fn mi_remove_set(this: Id, _: Sel, other: Id) {
    let o = index_set(other);
    edit(this, |s| o.ranges().for_each(|(a, b)| s.remove(a, b)));
}
extern "C-unwind" fn mi_clear(this: Id, _: Sel) {
    edit(this, |s| *s = Indexes::default());
}
extern "C-unwind" fn mi_shift(this: Id, _: Sel, at: usize, by: isize) {
    edit(this, |s| s.shift(at, by));
}

// --- Arrays by index sets

extern "C-unwind" fn array_at(this: Id, _: Sel, indexes: Id) -> Id {
    os_objects_at(this, std::ptr::null(), indexes)
}
extern "C-unwind" fn array_passing(this: Id, _: Sel, block: Id) -> Id {
    let mut out = Indexes::default();
    let items = members(this).unwrap_or_default();
    each((0..items.len()).map(|i| (i, 0)).collect(), 0, |(i, _), stop| {
        if call(block, &[items[i] as u64, i as u64, stop as u64]) & 0xff != 0 {
            out.insert(i, i + 1);
        }
        true
    });
    new_index_set(out)
}
extern "C-unwind" fn array_remove_at(this: Id, _: Sel, indexes: Id) {
    for i in indexes_of(indexes).into_iter().rev() {
        send(this, "removeObjectAtIndex:", &[i]);
    }
}
extern "C-unwind" fn array_insert_at(this: Id, _: Sel, objects: Id, indexes: Id) {
    for (o, i) in members(objects).unwrap_or_default().into_iter().zip(indexes_of(indexes)) {
        send(this, "insertObject:atIndex:", &[o as usize, i]);
    }
}
extern "C-unwind" fn array_replace_at(this: Id, _: Sel, indexes: Id, objects: Id) {
    for (o, i) in members(objects).unwrap_or_default().into_iter().zip(indexes_of(indexes)) {
        send(this, "replaceObjectAtIndex:withObject:", &[i, o as usize]);
    }
}

// ---------------------------------------------------------------- NSIndexPath

#[derive(Clone, Default, PartialEq, PartialOrd)]
struct Path(Vec<usize>);
fn path(o: Id) -> Vec<usize> {
    with::<Path, _>(o, |p| p.0.clone())
}
fn new_path(p: Vec<usize>) -> Id {
    make(class("NSIndexPath"), Path(p))
}
fn slice(indexes: *const usize, count: usize) -> Vec<usize> {
    if count == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(indexes, count) }.to_vec() }
}
extern "C-unwind" fn ip_one(_: Id, _: Sel, i: usize) -> Id {
    new_path(vec![i])
}
extern "C-unwind" fn ip_many(_: Id, _: Sel, indexes: *const usize, count: usize) -> Id {
    new_path(slice(indexes, count))
}
/// `indexPathForItem:inSection:` (and row).
extern "C-unwind" fn ip_item(_: Id, _: Sel, item: usize, section: usize) -> Id {
    new_path(vec![section, item])
}
extern "C-unwind" fn ip_init(this: Id, _: Sel, indexes: *const usize, count: usize) -> Id {
    with::<Path, _>(this, |p| p.0 = slice(indexes, count));
    this
}
extern "C-unwind" fn ip_init_one(this: Id, _: Sel, i: usize) -> Id {
    with::<Path, _>(this, |p| p.0 = vec![i]);
    this
}
extern "C-unwind" fn ip_length(this: Id, _: Sel) -> usize {
    path(this).len()
}
extern "C-unwind" fn ip_at(this: Id, _: Sel, at: usize) -> usize {
    path(this).get(at).copied().unwrap_or(NOT_FOUND)
}
extern "C-unwind" fn ip_part<const I: usize>(this: Id, s: Sel) -> usize {
    ip_at(this, s, I)
}
extern "C-unwind" fn ip_adding(this: Id, _: Sel, i: usize) -> Id {
    let mut p = path(this);
    p.push(i);
    new_path(p)
}
extern "C-unwind" fn ip_parent(this: Id, _: Sel) -> Id {
    let mut p = path(this);
    p.pop();
    new_path(p)
}
extern "C-unwind" fn ip_get(this: Id, _: Sel, out: *mut usize) {
    let p = path(this);
    unsafe { std::ptr::copy_nonoverlapping(p.as_ptr(), out, p.len()) };
}
extern "C-unwind" fn ip_get_range(this: Id, _: Sel, out: *mut usize, r: NSRange) {
    let p = path(this);
    let part = p.get(r.location..r.location + r.length).unwrap_or_default();
    unsafe { std::ptr::copy_nonoverlapping(part.as_ptr(), out, part.len()) };
}
extern "C-unwind" fn ip_compare(this: Id, _: Sel, other: Id) -> isize {
    path(this).cmp(&path(other)) as isize
}
extern "C-unwind" fn ip_equal(this: Id, _: Sel, other: Id) -> bool {
    this == other || is_a(other, "NSIndexPath") && path(this) == path(other)
}
extern "C-unwind" fn ip_hash(this: Id, _: Sel) -> usize {
    path(this).iter().fold(11, |h, i| h.wrapping_mul(31).wrapping_add(*i))
}
extern "C-unwind" fn ip_description(this: Id, _: Sel) -> Id {
    let p = path(this);
    let all: Vec<String> = p.iter().map(usize::to_string).collect();
    text(&format!("<NSIndexPath: {this:p}> {{length = {}, path = {}}}", p.len(), all.join(" - ")))
}

pub fn register() {
    let c = define::<Sort>("NSSortDescriptor", "NSObject");
    class_methods(c, &[
        ("sortDescriptorWithKey:ascending:", sort_make as P), ("sortDescriptorWithKey:ascending:selector:", sort_make_selector as P),
        ("sortDescriptorWithKey:ascending:comparator:", sort_make_comparator as P),
    ]);
    methods(c, &[
        ("initWithKey:ascending:", sort_init as P), ("initWithKey:ascending:selector:", sort_init_selector as P),
        ("initWithKey:ascending:comparator:", sort_init_comparator as P), ("key", sort_key as P), ("ascending", sort_ascending as P),
        ("selector", sort_selector as P), ("comparator", sort_comparator as P), ("compareObject:toObject:", sort_compare as P),
        ("reversedSortDescriptor", sort_reversed as P), ("copyWithZone:", same as P),
    ]);
    methods(class("NSSet"), &[
        ("sortedArrayUsingDescriptors:", sorted_array as P), ("isSubsetOfSet:", is_subset as P), ("intersectsSet:", intersects as P),
    ]);

    let c = crate::payload::define_class::<ArrayPayload>("NSOrderedSet", get_class("NSObject")) as Id;
    borrow(c, "NSArray", &[
        "count", "objectAtIndex:", "objectAtIndexedSubscript:", "firstObject", "lastObject", "containsObject:", "indexOfObject:", "enumerateObjectsUsingBlock:",
        "enumerateObjectsWithOptions:usingBlock:", "countByEnumeratingWithState:objects:count:",
    ]);
    class_methods(c, &[
        ("orderedSet", os_empty as P), ("orderedSetWithObject:", os_one as P), ("orderedSetWithArray:", os_from as P), ("orderedSetWithSet:", os_from as P),
        ("orderedSetWithOrderedSet:", os_from as P), ("orderedSetWithCapacity:", os_empty as P),
    ]);
    methods(c, &[
        ("init", os_init as P), ("initWithArray:", os_init_with as P), ("initWithSet:", os_init_with as P), ("initWithOrderedSet:", os_init_with as P),
        ("initWithObject:", os_init_one as P), ("initWithObjects:count:", os_init_counted as P), ("initWithCapacity:", os_init as P), ("array", os_array as P),
        ("set", os_set as P), ("copyWithZone:", os_copy as P), ("mutableCopyWithZone:", os_mutable_copy as P), ("isEqual:", os_equal as P),
        ("isEqualToOrderedSet:", os_equal as P), ("hash", t_hash as P), ("reversedOrderedSet", os_reversed as P), ("objectsAtIndexes:", os_objects_at as P),
        ("sortedArrayUsingDescriptors:", sorted_array as P), ("isSubsetOfOrderedSet:", is_subset as P), ("isSubsetOfSet:", is_subset as P),
        ("intersectsOrderedSet:", intersects as P), ("intersectsSet:", intersects as P), ("indexesOfObjectsPassingTest:", array_passing as P),
    ]);
    let c = crate::payload::define_class::<ArrayPayload>("NSMutableOrderedSet", get_class("NSOrderedSet")) as Id;
    borrow(c, "NSMutableArray", &["removeObject:", "removeObjectAtIndex:", "removeAllObjects", "removeObjectsInArray:", "removeObjectsInRange:", "exchangeObjectAtIndex:withObjectAtIndex:"]);
    methods(c, &[
        ("addObject:", os_add as P), ("addObjectsFromArray:", os_add_all as P), ("unionSet:", os_add_all as P), ("unionOrderedSet:", os_add_all as P),
        ("minusSet:", os_minus as P), ("minusOrderedSet:", os_minus as P), ("intersectSet:", os_intersect as P), ("intersectOrderedSet:", os_intersect as P),
        ("insertObject:atIndex:", os_insert as P), ("replaceObjectAtIndex:withObject:", os_replace as P), ("setObject:atIndex:", os_replace as P),
        ("removeObjectsAtIndexes:", array_remove_at as P), ("moveObjectsAtIndexes:toIndex:", os_move as P), ("sortUsingComparator:", os_sort as P),
    ]);

    let c = define::<Counts>("NSCountedSet", "NSMutableSet");
    class_methods(c, &[("setWithArray:", cs_from as P), ("setWithSet:", cs_from as P)]);
    methods(c, &[
        ("init", init::<Counts> as P), ("initWithCapacity:", init::<Counts> as P), ("initWithArray:", cs_init_with as P), ("initWithSet:", cs_init_with as P),
        ("addObject:", cs_add as P), ("removeObject:", cs_remove as P), ("countForObject:", cs_count_of as P), ("count", cs_count as P),
        ("allObjects", cs_all as P), ("containsObject:", cs_contains as P), ("removeAllObjects", cs_clear as P),
    ]);

    let c = define::<Table>("NSMapTable", "NSObject");
    class_methods(c, &[
        ("mapTableWithKeyOptions:valueOptions:", mt_make as P), ("strongToStrongObjectsMapTable", mt_with::<0, 0> as P),
        ("weakToStrongObjectsMapTable", mt_with::<WEAK, 0> as P), ("strongToWeakObjectsMapTable", mt_with::<0, WEAK> as P),
        ("weakToWeakObjectsMapTable", mt_with::<WEAK, WEAK> as P), ("mapTableWithStrongToStrongObjects", mt_with::<0, 0> as P),
        ("mapTableWithUnretainedToStrongObjects", mt_with::<{ 2 | POINTERS }, 0> as P), ("mapTableWithStrongToUnretainedObjects", mt_with::<0, 2> as P),
        ("mapTableWithUnretainedToUnretainedObjects", mt_with::<{ 2 | POINTERS }, 2> as P),
    ]);
    methods(c, &[
        ("init", init::<Table> as P), ("initWithKeyOptions:valueOptions:capacity:", mt_init as P), ("objectForKey:", mt_object as P),
        ("setObject:forKey:", mt_set as P), ("removeObjectForKey:", mt_remove as P), ("count", t_count as P), ("removeAllObjects", t_clear as P),
        ("keyEnumerator", mt_keys as P), ("objectEnumerator", mt_values as P), ("dictionaryRepresentation", mt_dictionary as P),
        ("countByEnumeratingWithState:objects:count:", t_fast as P),
    ]);
    let c = define::<Table>("NSHashTable", "NSObject");
    class_methods(c, &[("hashTableWithOptions:", ht_make as P), ("weakObjectsHashTable", ht_weak as P), ("hashTableWithWeakObjects", ht_weak as P)]);
    methods(c, &[
        ("init", init::<Table> as P), ("initWithOptions:capacity:", ht_init as P), ("addObject:", ht_add as P), ("removeObject:", mt_remove as P),
        ("member:", ht_member as P), ("containsObject:", ht_contains as P), ("allObjects", ht_all as P), ("anyObject", ht_any as P), ("count", t_count as P),
        ("removeAllObjects", t_clear as P), ("objectEnumerator", mt_keys as P), ("setRepresentation", ht_set as P),
        ("countByEnumeratingWithState:objects:count:", t_fast as P),
    ]);
    let c = define::<Pointers>("NSPointerArray", "NSObject");
    class_methods(c, &[
        ("pointerArrayWithOptions:", pa_make as P), ("weakObjectsPointerArray", pa_weak as P), ("pointerArrayWithWeakObjects", pa_weak as P),
        ("strongObjectsPointerArray", pa_strong as P),
    ]);
    methods(c, &[
        ("init", init::<Pointers> as P), ("initWithOptions:", pa_init as P), ("count", pa_count as P), ("pointerAtIndex:", pa_at as P),
        ("addPointer:", pa_add as P), ("insertPointer:atIndex:", pa_insert as P), ("replacePointerAtIndex:withPointer:", pa_replace as P),
        ("removePointerAtIndex:", pa_remove as P), ("compact", pa_compact as P), ("allObjects", pa_all as P),
    ]);

    let c = define::<Cache>("NSCache", "NSObject");
    methods(c, &[
        ("init", init::<Cache> as P), ("objectForKey:", nc_object as P), ("setObject:forKey:", nc_set as P), ("setObject:forKey:cost:", nc_set_cost as P),
        ("removeObjectForKey:", nc_remove as P), ("removeAllObjects", nc_clear as P), ("countLimit", nc_count_limit as P), ("setCountLimit:", nc_set_count_limit as P),
        ("totalCostLimit", nc_cost_limit as P), ("setTotalCostLimit:", nc_set_cost_limit as P), ("name", nc_name as P), ("setName:", nc_set_name as P),
        ("delegate", nc_delegate as P), ("setDelegate:", nc_set_delegate as P),
    ]);

    let c = define::<Indexes>("NSIndexSet", "NSObject");
    class_methods(c, &[("indexSet", is_empty_set as P), ("indexSetWithIndex:", is_one as P), ("indexSetWithIndexesInRange:", is_range as P)]);
    methods(c, &[
        ("init", init::<Indexes> as P), ("initWithIndex:", is_init_one as P), ("initWithIndexesInRange:", is_init_range as P), ("initWithIndexSet:", is_init_set as P),
        ("count", is_count as P), ("firstIndex", is_first as P), ("lastIndex", is_last as P), ("indexGreaterThanIndex:", is_greater as P),
        ("indexGreaterThanOrEqualToIndex:", is_greater_or as P), ("indexLessThanIndex:", is_less as P), ("indexLessThanOrEqualToIndex:", is_less_or as P),
        ("containsIndex:", is_contains as P), ("containsIndexesInRange:", is_contains_range as P), ("containsIndexes:", is_contains_set as P),
        ("intersectsIndexesInRange:", is_intersects as P), ("countOfIndexesInRange:", is_count_in as P), ("isEqualToIndexSet:", is_equal as P),
        ("isEqual:", is_equal as P), ("hash", is_hash as P), ("copyWithZone:", is_copy as P), ("mutableCopyWithZone:", is_mutable_copy as P),
        ("description", is_description as P), ("enumerateIndexesUsingBlock:", is_enumerate as P), ("enumerateIndexesWithOptions:usingBlock:", is_enumerate_options as P),
        ("enumerateIndexesInRange:options:usingBlock:", is_enumerate_in as P), ("enumerateRangesUsingBlock:", is_ranges as P),
        ("enumerateRangesInRange:options:usingBlock:", is_ranges_in as P), ("indexesPassingTest:", is_passing as P), ("indexPassingTest:", is_first_passing as P),
        ("getIndexes:maxCount:inIndexRange:", is_get as P),
    ]);
    let c = define::<Indexes>("NSMutableIndexSet", "NSIndexSet");
    methods(c, &[
        ("addIndex:", mi_add as P), ("addIndexesInRange:", mi_add_range as P), ("addIndexes:", mi_add_set as P), ("removeIndex:", mi_remove as P),
        ("removeIndexesInRange:", mi_remove_range as P), ("removeIndexes:", mi_remove_set as P), ("removeAllIndexes", mi_clear as P),
        ("shiftIndexesStartingAtIndex:by:", mi_shift as P),
    ]);
    methods(class("NSArray"), &[("objectsAtIndexes:", array_at as P), ("indexesOfObjectsPassingTest:", array_passing as P)]);
    methods(class("NSMutableArray"), &[
        ("removeObjectsAtIndexes:", array_remove_at as P), ("insertObjects:atIndexes:", array_insert_at as P), ("replaceObjectsAtIndexes:withObjects:", array_replace_at as P),
    ]);

    let c = define::<Path>("NSIndexPath", "NSObject");
    class_methods(c, &[
        ("indexPathWithIndex:", ip_one as P), ("indexPathWithIndexes:length:", ip_many as P), ("indexPathForItem:inSection:", ip_item as P), ("indexPathForRow:inSection:", ip_item as P),
    ]);
    methods(c, &[
        ("init", init::<Path> as P), ("initWithIndex:", ip_init_one as P), ("initWithIndexes:length:", ip_init as P), ("length", ip_length as P),
        ("indexAtPosition:", ip_at as P), ("section", ip_part::<0> as P), ("item", ip_part::<1> as P), ("row", ip_part::<1> as P),
        ("indexPathByAddingIndex:", ip_adding as P), ("indexPathByRemovingLastIndex", ip_parent as P), ("getIndexes:", ip_get as P), ("getIndexes:range:", ip_get_range as P),
        ("compare:", ip_compare as P), ("isEqual:", ip_equal as P), ("hash", ip_hash as P), ("description", ip_description as P), ("copyWithZone:", same as P),
    ]);
}
extern "C-unwind" fn t_hash(this: Id, _: Sel) -> usize {
    members(this).map_or(0, |m| m.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_objc::runtime::{objc_autoreleasePoolPop, objc_autoreleasePoolPush};

    fn list(v: &[&str]) -> Id {
        crate::init_foundation_classes();
        array(v.iter().map(|s| text(s)).collect())
    }
    fn strings(o: Id) -> Vec<String> {
        members(o).unwrap_or_default().into_iter().filter_map(string).collect()
    }

    #[test]
    fn ordered_sets_keep_their_order_and_one_of_each() {
        crate::init_foundation_classes();
        let s = send(class("NSMutableOrderedSet"), "orderedSetWithArray:", &[list(&["b", "a", "b", "c"]) as usize]);
        assert_eq!(strings(s), ["b", "a", "c"]);
        send(s, "addObject:", &[text("a") as usize]);
        send(s, "insertObject:atIndex:", &[text("z") as usize, 0]);
        send(s, "moveObjectsAtIndexes:toIndex:", &[new_index_set(range(1, 1)) as usize, 3]);
        assert_eq!(strings(s), ["z", "a", "c", "b"]);
        send(s, "minusSet:", &[send(class("NSSet"), "setWithArray:", &[list(&["z", "c"]) as usize]) as usize]);
        assert_eq!(strings(s), ["a", "b"]);
        let copy = send(s, "copy", &[]);
        assert!(objc_objects_equal(s, copy));
        let c = send(class("NSCountedSet"), "setWithArray:", &[list(&["x", "y", "x"]) as usize]);
        assert_eq!((send(c, "countForObject:", &[text("x") as usize]) as usize, send(c, "count", &[]) as usize), (2, 2));
    }

    #[test]
    fn weak_entries_go_with_their_objects() {
        crate::init_foundation_classes();
        let t = send(class("NSMapTable"), "strongToWeakObjectsMapTable", &[]);
        let h = send(class("NSHashTable"), "weakObjectsHashTable", &[]);
        let o = send(class("NSObject"), "new", &[]);
        // Looking an object up leaves a reference for the pool to give back.
        let pool = objc_autoreleasePoolPush();
        send(t, "setObject:forKey:", &[o as usize, text("k") as usize]);
        send(h, "addObject:", &[o as usize]);
        assert_eq!(send(t, "objectForKey:", &[text("k") as usize]), o);
        assert_eq!((send(t, "count", &[]) as usize, send(h, "count", &[]) as usize), (1, 1));
        objc_autoreleasePoolPop(pool);
        objc_release(o);
        assert_eq!((send(t, "count", &[]) as usize, send(h, "count", &[]) as usize), (0, 0));
    }

    #[test]
    fn caches_let_go_of_what_was_used_longest_ago() {
        crate::init_foundation_classes();
        let c = send(class("NSCache"), "new", &[]);
        send(c, "setCountLimit:", &[2]);
        let put = |k: &str| {
            send(c, "setObject:forKey:", &[text(k) as usize, text(k) as usize]);
        };
        let has = |k: &str| !send(c, "objectForKey:", &[text(k) as usize]).is_null();
        put("a");
        put("b");
        assert!(has("a"));
        put("c");
        assert_eq!([has("a"), has("b"), has("c")], [true, false, true]);
    }

    #[test]
    fn index_sets_join_split_and_shift() {
        let mut i = Indexes::default();
        i.insert(1, 3);
        i.insert(5, 8);
        i.insert(3, 5);
        assert_eq!(i.ranges().collect::<Vec<_>>(), [(1, 8)]);
        i.remove(4, 6);
        assert_eq!(i.all().collect::<Vec<_>>(), [1, 2, 3, 6, 7]);
        assert_eq!((i.at_or_after(4), i.at_or_before(5), i.at_or_after(8), i.at_or_before(0)), (Some(6), Some(3), None, None));
        let mut s = i.clone();
        s.shift(3, 2);
        assert_eq!(s.all().collect::<Vec<_>>(), [1, 2, 5, 8, 9]);
        i.shift(6, -3);
        assert_eq!(i.all().collect::<Vec<_>>(), [1, 2, 3, 4]);
        i.remove(0, 100);
        assert_eq!(i, Indexes::default());
    }

    #[test]
    fn descriptors_sort_by_key_then_by_the_next() {
        crate::init_foundation_classes();
        let row = |a: &str, b: i64| {
            let pairs = vec![(text("a"), text(a)), (text("b"), objc_autorelease(crate::values::nsnumber_int(b)))];
            objc_autorelease(crate::collections::nsdict_from_pairs(pairs))
        };
        let rows = array(vec![row("y", 1), row("x", 1), row("x", 2)]);
        let by = |k: &str, up: bool| send(class("NSSortDescriptor"), "sortDescriptorWithKey:ascending:", &[text(k) as usize, up as usize]);
        let sorted = send(rows, "sortedArrayUsingDescriptors:", &[array(vec![by("a", true), by("b", false)]) as usize]);
        let b: Vec<usize> = members(sorted).unwrap().into_iter().map(|r| send(send(r, "objectForKey:", &[text("b") as usize]), "integerValue", &[]) as usize).collect();
        assert_eq!(b, [2, 1, 1]);
    }
}
