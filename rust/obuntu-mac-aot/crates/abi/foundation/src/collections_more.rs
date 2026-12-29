//! The rest of what arrays, dictionaries and sets do. All of it is made from what they do
//! already, so a subclass of an app's that has only the few methods it must have gets it too.

use crate::attributed::NSRange;
use crate::extras::raise;
use crate::support::*;
use obuntu_abi_darwin::guest_call::call_c;

const CONCURRENT_OR_NOT: usize = 0;
const REVERSE: usize = 2;

fn index_set(all: impl IntoIterator<Item = usize>) -> Id {
    let s = send(class("NSMutableIndexSet"), "indexSet", &[]);
    for i in all {
        send(s, "addIndex:", &[i]);
    }
    s
}
fn indexes(s: Id) -> Vec<usize> {
    let mut v = Vec::new();
    let mut i = send(s, "firstIndex", &[]) as usize;
    while i != NOT_FOUND {
        v.push(i);
        i = send(s, "indexGreaterThanIndex:", &[i]) as usize;
    }
    v
}
fn same(a: Id, b: Id) -> bool {
    a == b || !a.is_null() && asks(a, "isEqual:", &[b as usize])
}
fn enumerator(all: Vec<Id>) -> Id {
    crate::system::enumerator_of(all)
}
fn copied(all: Vec<Id>, items: bool) -> Vec<Id> {
    if items { all.into_iter().map(|o| objc_autorelease(send(o, "copyWithZone:", &[0]))).collect() } else { all }
}
fn members(o: Id) -> Vec<Id> {
    if is_a(o, "NSOrderedSet") { list(send(o, "array", &[])) } else if is_a(o, "NSSet") { list(send(o, "allObjects", &[])) } else { list(o) }
}

// ---------------------------------------------------------------- Any of them

extern "C-unwind" fn forwards(o: Id, _: Sel) -> Id {
    enumerator(members(o))
}
extern "C-unwind" fn backwards(o: Id, _: Sel) -> Id {
    let mut all = members(o);
    all.reverse();
    enumerator(all)
}
extern "C-unwind" fn make_perform(o: Id, _: Sel, what: Sel, with: Id) {
    for i in members(o) {
        obuntu_abi_objc::runtime::objc_msgSend(i, what, with as usize, 0, 0, 0);
    }
}
extern "C-unwind" fn make_perform_plain(o: Id, s: Sel, what: Sel) {
    make_perform(o, s, what, NIL);
}
extern "C-unwind" fn described(o: Id, _: Sel, _: Id) -> Id {
    send(o, "description", &[])
}
extern "C-unwind" fn described_indented(o: Id, _: Sel, _: Id, _: usize) -> Id {
    send(o, "description", &[])
}
extern "C-unwind" fn each_with_options(o: Id, _: Sel, options: usize, block: Id) {
    let mut stop = 0u8;
    let mut all = members(o);
    if options & REVERSE != 0 {
        all.reverse();
    }
    for i in all {
        call(block, &[i as u64, &raw mut stop as u64]);
        if stop != 0 {
            return;
        }
    }
}

// ---------------------------------------------------------------- Arrays

fn part(o: Id, r: NSRange) -> (usize, Vec<Id>) {
    let all = list(o);
    let end = r.location.saturating_add(r.length);
    if end > all.len() {
        raise("NSRangeException", &format!("-[NSArray]: range {{{}, {}}} extends beyond bounds [0 .. {}]", r.location, r.length, all.len()));
        return (0, Vec::new());
    }
    (r.location, all[r.location..end].to_vec())
}
extern "C-unwind" fn index_in(o: Id, _: Sel, what: Id, r: NSRange) -> usize {
    let (at, all) = part(o, r);
    all.iter().position(|&i| same(i, what)).map_or(NOT_FOUND, |i| at + i)
}
extern "C-unwind" fn index_identical(o: Id, _: Sel, what: Id) -> usize {
    list(o).iter().position(|&i| i == what).unwrap_or(NOT_FOUND)
}
extern "C-unwind" fn index_identical_in(o: Id, _: Sel, what: Id, r: NSRange) -> usize {
    let (at, all) = part(o, r);
    all.iter().position(|&i| i == what).map_or(NOT_FOUND, |i| at + i)
}
extern "C-unwind" fn get_part(o: Id, _: Sel, to: *mut Id, r: NSRange) {
    let all = if is_a(o, "NSOrderedSet") { part(send(o, "array", &[]), r).1 } else { part(o, r).1 };
    // SAFETY: the caller has room for the range it asks for.
    unsafe { std::ptr::copy_nonoverlapping(all.as_ptr(), to, all.len()) };
}
extern "C-unwind" fn get_all(o: Id, _: Sel, to: *mut Id) {
    let all = members(o);
    // SAFETY: the caller has room for all there are.
    unsafe { std::ptr::copy_nonoverlapping(all.as_ptr(), to, all.len()) };
}
extern "C-unwind" fn first_common(o: Id, _: Sel, other: Id) -> Id {
    let others = list(other);
    list(o).into_iter().find(|&i| others.iter().any(|&j| same(i, j))).unwrap_or(NIL)
}
fn sorted(mut all: Vec<Id>, function: usize, context: usize) -> Vec<Id> {
    all.sort_by(|&a, &b| (call_c(function, &[a as u64, b as u64, context as u64]) as i64).cmp(&0));
    all
}
extern "C-unwind" fn sorted_by_function(o: Id, _: Sel, function: usize, context: usize) -> Id {
    array(sorted(list(o), function, context))
}
extern "C-unwind" fn sort_by_function(o: Id, _: Sel, function: usize, context: usize) {
    let s = array(sorted(list(o), function, context));
    send(o, "setArray:", &[s as usize]);
}
/// What makes sorting an array like one before it faster: nothing is needed for that.
extern "C-unwind" fn sorted_hint(_: Id, _: Sel) -> Id {
    send(class("NSData"), "data", &[])
}
extern "C-unwind" fn each_at(o: Id, _: Sel, at: Id, options: usize, block: Id) {
    let mut stop = 0u8;
    let mut which = indexes(at);
    if options & REVERSE != 0 {
        which.reverse();
    }
    for i in which {
        call(block, &[send(o, "objectAtIndex:", &[i]) as u64, i as u64, &raw mut stop as u64]);
        if stop != 0 {
            return;
        }
    }
}
fn passing(o: Id, mut which: Vec<usize>, options: usize, block: Id, only_one: bool) -> Vec<usize> {
    let all = members(o);
    let mut stop = 0u8;
    if options & REVERSE != 0 {
        which.reverse();
    }
    let mut found = Vec::new();
    for i in which {
        if call(block, &[all[i] as u64, i as u64, &raw mut stop as u64]) as u8 != 0 {
            found.push(i);
            if only_one {
                break;
            }
        }
        if stop != 0 {
            break;
        }
    }
    found
}
fn every(o: Id) -> Vec<usize> {
    (0..send(o, "count", &[]) as usize).collect()
}
extern "C-unwind" fn index_passing(o: Id, _: Sel, block: Id) -> usize {
    passing(o, every(o), CONCURRENT_OR_NOT, block, true).first().copied().unwrap_or(NOT_FOUND)
}
extern "C-unwind" fn index_passing_with(o: Id, _: Sel, options: usize, block: Id) -> usize {
    passing(o, every(o), options, block, true).first().copied().unwrap_or(NOT_FOUND)
}
extern "C-unwind" fn index_passing_at(o: Id, _: Sel, at: Id, options: usize, block: Id) -> usize {
    passing(o, indexes(at), options, block, true).first().copied().unwrap_or(NOT_FOUND)
}
extern "C-unwind" fn indexes_passing_with(o: Id, _: Sel, options: usize, block: Id) -> Id {
    index_set(passing(o, every(o), options, block, false))
}
extern "C-unwind" fn indexes_passing_at(o: Id, _: Sel, at: Id, options: usize, block: Id) -> Id {
    index_set(passing(o, indexes(at), options, block, false))
}
extern "C-unwind" fn with_extensions(o: Id, _: Sel, wanted: Id) -> Id {
    let wanted: Vec<String> = list(wanted).into_iter().filter_map(string).collect();
    array(list(o).into_iter().filter(|&p| string(send(p, "pathExtension", &[])).is_some_and(|e| wanted.contains(&e))).collect())
}
extern "C-unwind" fn init_with(o: Id, _: Sel, from: *const Id, n: usize) -> Id {
    // SAFETY: the caller's objects.
    let all = if n == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(from, n) }.to_vec() };
    send(o, "initWithArray:", &[array(all) as usize])
}
extern "C-unwind" fn class_with(c: Id, s: Sel, from: *const Id, n: usize) -> Id {
    objc_autorelease(init_with(send(c, "alloc", &[]), s, from, n))
}
extern "C-unwind" fn observe_items(o: Id, _: Sel, observer: Id, at: Id, path: Id, options: usize, context: usize) {
    for i in indexes(at) {
        send(send(o, "objectAtIndex:", &[i]), "addObserver:forKeyPath:options:context:", &[observer as usize, path as usize, options, context]);
    }
}
extern "C-unwind" fn unobserve_items(o: Id, _: Sel, observer: Id, at: Id, path: Id) {
    for i in indexes(at) {
        send(send(o, "objectAtIndex:", &[i]), "removeObserver:forKeyPath:", &[observer as usize, path as usize]);
    }
}

fn remove_where(o: Id, r: NSRange, f: impl Fn(Id) -> bool) {
    let (at, all) = part(o, r);
    for i in (0..all.len()).rev().filter(|&i| f(all[i])) {
        send(o, "removeObjectAtIndex:", &[at + i]);
    }
}
extern "C-unwind" fn remove_in(o: Id, _: Sel, what: Id, r: NSRange) {
    remove_where(o, r, |i| same(i, what));
}
extern "C-unwind" fn remove_identical_in(o: Id, _: Sel, what: Id, r: NSRange) {
    remove_where(o, r, |i| i == what);
}
extern "C-unwind" fn replace_range(o: Id, _: Sel, r: NSRange, with: Id) {
    let new = list(with);
    part(o, r);
    for i in (r.location..r.location + r.length).rev() {
        send(o, "removeObjectAtIndex:", &[i]);
    }
    for (n, i) in new.into_iter().enumerate() {
        send(o, "insertObject:atIndex:", &[i as usize, r.location + n]);
    }
}
extern "C-unwind" fn replace_range_from(o: Id, s: Sel, r: NSRange, with: Id, from: NSRange) {
    replace_range(o, s, r, array(part(with, from).1));
}
extern "C-unwind" fn set_array(o: Id, _: Sel, to: Id) {
    let new = members(to);
    send(o, "removeAllObjects", &[]);
    for i in new {
        send(o, "addObject:", &[i as usize]);
    }
}
extern "C-unwind" fn sort_with_options(o: Id, _: Sel, _options: usize, block: Id) {
    send(o, "sortUsingComparator:", &[block as usize]);
}

// ---------------------------------------------------------------- Differences

/// What has to be done to one list to have another: places in the old one to take out, and
/// things to put in at places of the new one.
struct Difference {
    gone: Vec<(usize, Held)>,
    new: Vec<(usize, Held)>,
}
#[derive(Default)]
struct Kept(Option<Difference>);
/// By the longest list of things both have in the same order.
fn difference(old: &[Id], new: &[Id]) -> Difference {
    let (n, m) = (old.len(), new.len());
    let start = old.iter().zip(new).take_while(|(a, b)| same(**a, **b)).count();
    let end = old[start..].iter().rev().zip(new[start..].iter().rev()).take_while(|(a, b)| same(**a, **b)).count();
    let (a, b) = (&old[start..n - end], &new[start..m - end]);
    let wide = b.len() + 1;
    let mut best = vec![0u32; (a.len() + 1) * wide];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            best[i * wide + j] = if same(a[i], b[j]) { best[(i + 1) * wide + j + 1] + 1 } else { best[(i + 1) * wide + j].max(best[i * wide + j + 1]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut d = Difference { gone: Vec::new(), new: Vec::new() };
    while i < a.len() || j < b.len() {
        if i < a.len() && j < b.len() && same(a[i], b[j]) {
            (i, j) = (i + 1, j + 1);
        } else if j == b.len() || i < a.len() && best[(i + 1) * wide + j] >= best[i * wide + j + 1] {
            d.gone.push((start + i, Held::new(a[i])));
            i += 1;
        } else {
            d.new.push((start + j, Held::new(b[j])));
            j += 1;
        }
    }
    d
}
extern "C-unwind" fn difference_from(o: Id, _: Sel, old: Id) -> Id {
    make(class("NSOrderedCollectionDifference"), Kept(Some(difference(&members(old), &members(o)))))
}
fn applied(o: Id, d: Id) -> Option<Vec<Id>> {
    let mut all = members(o);
    with::<Kept, _>(d, |k| {
        let k = k.0.as_ref()?;
        for (i, _) in k.gone.iter().rev() {
            if *i >= all.len() {
                return None;
            }
            all.remove(*i);
        }
        for (i, v) in &k.new {
            if *i > all.len() {
                return None;
            }
            all.insert(*i, v.get());
        }
        Some(())
    })?;
    Some(all)
}
extern "C-unwind" fn with_difference(o: Id, _: Sel, d: Id) -> Id {
    applied(o, d).map_or(NIL, array)
}
extern "C-unwind" fn apply_difference(o: Id, s: Sel, d: Id) {
    if let Some(all) = applied(o, d) {
        set_array(o, s, array(all));
    }
}
fn changes(d: Id, kind: usize) -> Id {
    let all: Vec<(usize, Held)> = with::<Kept, _>(d, |k| k.0.as_ref().map(|k| if kind == 0 { k.new.clone() } else { k.gone.clone() }).unwrap_or_default());
    array(all.into_iter().map(|(i, v)| make(class("NSOrderedCollectionChange"), Change { object: v, kind, index: i })).collect())
}
#[derive(Default)]
struct Change {
    object: Held,
    kind: usize,
    index: usize,
}
extern "C-unwind" fn insertions(d: Id, _: Sel) -> Id {
    changes(d, 0)
}
extern "C-unwind" fn removals(d: Id, _: Sel) -> Id {
    changes(d, 1)
}
extern "C-unwind" fn has_changes(d: Id, _: Sel) -> bool {
    with::<Kept, _>(d, |k| k.0.as_ref().is_some_and(|k| !k.gone.is_empty() || !k.new.is_empty()))
}
extern "C-unwind" fn change_object(c: Id, _: Sel) -> Id {
    with::<Change, _>(c, |c| c.object.get())
}
extern "C-unwind" fn change_kind(c: Id, _: Sel) -> usize {
    with::<Change, _>(c, |c| c.kind)
}
extern "C-unwind" fn change_index(c: Id, _: Sel) -> usize {
    with::<Change, _>(c, |c| c.index)
}

// ---------------------------------------------------------------- Dictionaries

fn pairs(o: Id) -> Vec<(Id, Id)> {
    list(send(o, "allKeys", &[])).into_iter().map(|k| (k, send(o, "objectForKey:", &[k as usize]))).collect()
}
extern "C-unwind" fn keys(o: Id, _: Sel) -> Id {
    enumerator(list(send(o, "allKeys", &[])))
}
extern "C-unwind" fn values(o: Id, _: Sel) -> Id {
    enumerator(pairs(o).into_iter().map(|p| p.1).collect())
}
extern "C-unwind" fn keys_for(o: Id, _: Sel, what: Id) -> Id {
    array(pairs(o).into_iter().filter(|p| same(p.1, what)).map(|p| p.0).collect())
}
extern "C-unwind" fn objects_for(o: Id, _: Sel, keys: Id, missing: Id) -> Id {
    array(list(keys).into_iter().map(|k| send(o, "objectForKey:", &[k as usize])).map(|v| if v.is_null() { missing } else { v }).collect())
}
extern "C-unwind" fn get_pairs(o: Id, _: Sel, objects: *mut Id, keys: *mut Id, n: usize) {
    for (i, (k, v)) in pairs(o).into_iter().take(n).enumerate() {
        // SAFETY: the caller has room for as many as it says.
        unsafe {
            if !objects.is_null() {
                *objects.add(i) = v;
            }
            if !keys.is_null() {
                *keys.add(i) = k;
            }
        }
    }
}
extern "C-unwind" fn get_all_pairs(o: Id, s: Sel, objects: *mut Id, keys: *mut Id) {
    get_pairs(o, s, objects, keys, usize::MAX);
}
fn by_value(o: Id, f: impl Fn(Id, Id) -> i64) -> Id {
    let mut all = pairs(o);
    all.sort_by(|a, b| f(a.1, b.1).cmp(&0));
    array(all.into_iter().map(|p| p.0).collect())
}
extern "C-unwind" fn keys_sorted_selector(o: Id, _: Sel, how: Sel) -> Id {
    by_value(o, |a, b| obuntu_abi_objc::runtime::objc_msgSend(a, how, b as usize, 0, 0, 0) as i64)
}
extern "C-unwind" fn keys_sorted_block(o: Id, _: Sel, block: Id) -> Id {
    by_value(o, |a, b| call(block, &[a as u64, b as u64]) as i64)
}
extern "C-unwind" fn keys_sorted_options(o: Id, s: Sel, _: usize, block: Id) -> Id {
    keys_sorted_block(o, s, block)
}
extern "C-unwind" fn keys_passing_with(o: Id, _: Sel, _options: usize, block: Id) -> Id {
    let mut stop = 0u8;
    let mut found = Vec::new();
    for (k, v) in pairs(o) {
        if call(block, &[k as u64, v as u64, &raw mut stop as u64]) as u8 != 0 {
            found.push(k);
        }
        if stop != 0 {
            break;
        }
    }
    send(class("NSSet"), "setWithArray:", &[array(found) as usize])
}
extern "C-unwind" fn keys_passing(o: Id, s: Sel, block: Id) -> Id {
    keys_passing_with(o, s, 0, block)
}
extern "C-unwind" fn strings_file(o: Id, _: Sel) -> Id {
    let quoted = |v: Id| {
        let s = string(send(v, "description", &[])).unwrap_or_default();
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n"))
    };
    text(&pairs(o).into_iter().map(|(k, v)| format!("{} = {};\n", quoted(k), quoted(v))).collect::<String>())
}
extern "C-unwind" fn init_dictionary_copying(o: Id, _: Sel, from: Id, copy: bool) -> Id {
    let all = pairs(from);
    let v = copied(all.iter().map(|p| p.1).collect(), copy);
    init_dictionary_lists(o, std::ptr::null(), array(v), array(all.into_iter().map(|p| p.0).collect()))
}
extern "C-unwind" fn init_dictionary_lists(o: Id, _: Sel, objects: Id, keys: Id) -> Id {
    let (v, k) = (list(objects), list(keys));
    if v.len() != k.len() {
        raise("NSInvalidArgumentException", &format!("-[NSDictionary initWithObjects:forKeys:]: count of objects ({}) differs from count of keys ({})", v.len(), k.len()));
        return NIL;
    }
    send(o, "initWithObjects:forKeys:count:", &[v.as_ptr() as usize, k.as_ptr() as usize, v.len()])
}
extern "C-unwind" fn dictionary_lists(c: Id, s: Sel, objects: Id, keys: Id) -> Id {
    objc_autorelease(init_dictionary_lists(send(c, "alloc", &[]), s, objects, keys))
}
extern "C-unwind" fn remove_keys(o: Id, _: Sel, keys: Id) {
    for k in list(keys) {
        send(o, "removeObjectForKey:", &[k as usize]);
    }
}
extern "C-unwind" fn set_dictionary(o: Id, _: Sel, to: Id) {
    let all = pairs(to);
    send(o, "removeAllObjects", &[]);
    for (k, v) in all {
        send(o, "setObject:forKey:", &[v as usize, k as usize]);
    }
}
/// Keys to share between dictionaries: the keys are all there is to it.
extern "C-unwind" fn shared_keys(_: Id, _: Sel, keys: Id) -> Id {
    send(class("NSSet"), "setWithArray:", &[keys as usize])
}
extern "C-unwind" fn with_shared_keys(c: Id, _: Sel, _: Id) -> Id {
    send(c, "dictionary", &[])
}

/// One thing a file's attributes say.
fn attribute(o: Id, key: &str) -> Id {
    send(o, "objectForKey:", &[text(key) as usize])
}
macro_rules! attributes {
    ($($sel:literal $key:literal $as:literal),*) => {&[$(($sel, {
        extern "C-unwind" fn f(o: Id, _: Sel) -> usize {
            let v = attribute(o, $key);
            if v.is_null() || $as == "" { v as usize } else if $as == "boolValue" { asks(v, $as, &[]) as usize } else { send(v, $as, &[]) as usize }
        }
        f as P
    })),*]};
}

// ---------------------------------------------------------------- Sets

fn union(o: Id, more: Vec<Id>) -> Id {
    let mut all = members(o);
    all.extend(more.into_iter().filter(|o| !o.is_null()));
    send(class("NSSet"), "setWithArray:", &[array(all) as usize])
}
extern "C-unwind" fn and_object(o: Id, _: Sel, new: Id) -> Id {
    union(o, vec![new])
}
extern "C-unwind" fn and_all(o: Id, _: Sel, more: Id) -> Id {
    union(o, members(more))
}
extern "C-unwind" fn objects_passing_with(o: Id, _: Sel, _: usize, block: Id) -> Id {
    let mut stop = 0u8;
    let mut found = Vec::new();
    for i in members(o) {
        if call(block, &[i as u64, &raw mut stop as u64]) as u8 != 0 {
            found.push(i);
        }
        if stop != 0 {
            break;
        }
    }
    send(class("NSSet"), "setWithArray:", &[array(found) as usize])
}
extern "C-unwind" fn objects_passing(o: Id, s: Sel, block: Id) -> Id {
    objects_passing_with(o, s, 0, block)
}
extern "C-unwind" fn init_set(o: Id, _: Sel, from: Id) -> Id {
    send(o, "initWithArray:", &[array(members(from)) as usize])
}
extern "C-unwind" fn init_set_copying(o: Id, _: Sel, from: Id, copy: bool) -> Id {
    send(o, "initWithArray:", &[array(copied(members(from), copy)) as usize])
}
extern "C-unwind" fn set_with_set(c: Id, _: Sel, from: Id) -> Id {
    objc_autorelease(init_set(send(c, "alloc", &[]), std::ptr::null(), from))
}
extern "C-unwind" fn add_all(o: Id, _: Sel, more: Id) {
    for i in members(more) {
        send(o, "addObject:", &[i as usize]);
    }
}
extern "C-unwind" fn take_all(o: Id, _: Sel, less: Id) {
    for i in members(less) {
        send(o, "removeObject:", &[i as usize]);
    }
}
extern "C-unwind" fn keep_common(o: Id, _: Sel, other: Id) {
    for i in members(o) {
        if !asks(other, "containsObject:", &[i as usize]) {
            send(o, "removeObject:", &[i as usize]);
        }
    }
}
extern "C-unwind" fn init_empty(o: Id, _: Sel, _: usize) -> Id {
    send(o, "init", &[])
}
extern "C-unwind" fn filter(o: Id, _: Sel, predicate: Id) {
    for i in members(o) {
        if !asks(predicate, "evaluateWithObject:", &[i as usize]) {
            send(o, "removeObject:", &[i as usize]);
        }
    }
}
extern "C-unwind" fn filtered_ordered(o: Id, _: Sel, predicate: Id) -> Id {
    let all = members(o).into_iter().filter(|&i| asks(predicate, "evaluateWithObject:", &[i as usize])).collect();
    send(class("NSOrderedSet"), "orderedSetWithArray:", &[array(all) as usize])
}
extern "C-unwind" fn sorted_by_block(o: Id, _: Sel, block: Id) -> Id {
    send(send(o, "array", &[]), "sortedArrayUsingComparator:", &[block as usize])
}
extern "C-unwind" fn sort_ordered(o: Id, _: Sel, by: Id) {
    let all = send(send(o, "array", &[]), "sortedArrayUsingDescriptors:", &[by as usize]);
    send(o, "removeAllObjects", &[]);
    add_all(o, std::ptr::null(), all);
}
extern "C-unwind" fn insert_at(o: Id, _: Sel, new: Id, at: Id) {
    for (v, i) in list(new).into_iter().zip(indexes(at)) {
        send(o, "insertObject:atIndex:", &[v as usize, i]);
    }
}

// ---------------------------------------------------------------- Hash tables, indexes, pointers

fn table(o: Id) -> Vec<Id> {
    list(send(o, "allObjects", &[]))
}
extern "C-unwind" fn table_intersects(o: Id, _: Sel, other: Id) -> bool {
    table(o).into_iter().any(|i| asks(other, "containsObject:", &[i as usize]))
}
extern "C-unwind" fn table_union(o: Id, _: Sel, other: Id) {
    table(other).into_iter().for_each(|i| {
        send(o, "addObject:", &[i as usize]);
    });
}
extern "C-unwind" fn table_minus(o: Id, _: Sel, other: Id) {
    table(other).into_iter().for_each(|i| {
        send(o, "removeObject:", &[i as usize]);
    });
}
extern "C-unwind" fn table_common(o: Id, s: Sel, other: Id) {
    keep_common_table(o, s, other);
}
extern "C-unwind" fn keep_common_table(o: Id, _: Sel, other: Id) {
    for i in table(o) {
        if !asks(other, "containsObject:", &[i as usize]) {
            send(o, "removeObject:", &[i as usize]);
        }
    }
}
extern "C-unwind" fn ranges_with(o: Id, _: Sel, options: usize, block: Id) {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for i in indexes(o) {
        match runs.last_mut() {
            Some(r) if r.0 + r.1 == i => r.1 += 1,
            _ => runs.push((i, 1)),
        }
    }
    if options & REVERSE != 0 {
        runs.reverse();
    }
    let mut stop = 0u8;
    for (at, n) in runs {
        call(block, &[at as u64, n as u64, &raw mut stop as u64]);
        if stop != 0 {
            return;
        }
    }
}
extern "C-unwind" fn index_set_passing(o: Id, _: Sel, options: usize, block: Id) -> Id {
    let mut all = indexes(o);
    if options & REVERSE != 0 {
        all.reverse();
    }
    let mut stop = 0u8;
    let mut found = Vec::new();
    for i in all {
        if call(block, &[i as u64, &raw mut stop as u64]) as u8 != 0 {
            found.push(i);
        }
        if stop != 0 {
            break;
        }
    }
    index_set(found)
}
extern "C-unwind" fn set_count(o: Id, _: Sel, n: usize) {
    let mut now = send(o, "count", &[]) as usize;
    while now < n {
        send(o, "addPointer:", &[0]);
        now += 1;
    }
    while now > n {
        now -= 1;
        send(o, "removePointerAtIndex:", &[now]);
    }
}

pub(crate) fn register() {
    let of = |names: &[&str], what: &[(&str, P)]| names.iter().for_each(|n| methods(class(n), what));
    of(&["NSArray", "NSSet", "NSOrderedSet"], &[
        ("objectEnumerator", forwards as P),
        ("makeObjectsPerformSelector:", make_perform_plain as P),
        ("makeObjectsPerformSelector:withObject:", make_perform as P),
        ("descriptionWithLocale:", described as P),
        ("descriptionWithLocale:indent:", described_indented as P),
        ("getObjects:", get_all as P),
    ]);
    of(&["NSDictionary", "NSNumber", "NSDate"], &[("descriptionWithLocale:", described as P), ("descriptionWithLocale:indent:", described_indented as P)]);
    of(&["NSArray", "NSOrderedSet"], &[
        ("reverseObjectEnumerator", backwards as P),
        ("getObjects:range:", get_part as P),
        ("indexOfObjectPassingTest:", index_passing as P),
        ("indexOfObjectWithOptions:passingTest:", index_passing_with as P),
        ("indexOfObjectAtIndexes:options:passingTest:", index_passing_at as P),
        ("indexesOfObjectsWithOptions:passingTest:", indexes_passing_with as P),
        ("indexesOfObjectsAtIndexes:options:passingTest:", indexes_passing_at as P),
        ("enumerateObjectsAtIndexes:options:usingBlock:", each_at as P),
        ("differenceFromArray:", difference_from as P),
        ("differenceFromOrderedSet:", difference_from as P),
    ]);
    let a = class("NSArray");
    methods(a, &[
        ("indexOfObject:inRange:", index_in as P),
        ("indexOfObjectIdenticalTo:", index_identical as P),
        ("indexOfObjectIdenticalTo:inRange:", index_identical_in as P),
        ("firstObjectCommonWithArray:", first_common as P),
        ("sortedArrayUsingFunction:context:", sorted_by_function as P),
        ("sortedArrayUsingFunction:context:hint:", sorted_by_function as P),
        ("sortedArrayHint", sorted_hint as P),
        ("pathsMatchingExtensions:", with_extensions as P),
        ("initWithObjects:count:", init_with as P),
        ("addObserver:toObjectsAtIndexes:forKeyPath:options:context:", observe_items as P),
        ("removeObserver:fromObjectsAtIndexes:forKeyPath:", unobserve_items as P),
        ("arrayByApplyingDifference:", with_difference as P),
    ]);
    methods(class("NSMutableArray"), &[
        ("removeObject:inRange:", remove_in as P),
        ("removeObjectIdenticalTo:inRange:", remove_identical_in as P),
        ("replaceObjectsInRange:withObjectsFromArray:", replace_range as P),
        ("replaceObjectsInRange:withObjectsFromArray:range:", replace_range_from as P),
        ("setArray:", set_array as P),
        ("sortUsingFunction:context:", sort_by_function as P),
        ("sortWithOptions:usingComparator:", sort_with_options as P),
        ("applyDifference:", apply_difference as P),
    ]);
    let d = define::<Kept>("NSOrderedCollectionDifference", "NSObject");
    methods(d, &[("insertions", insertions as P), ("removals", removals as P), ("hasChanges", has_changes as P)]);
    let c = define::<Change>("NSOrderedCollectionChange", "NSObject");
    methods(c, &[("object", change_object as P), ("changeType", change_kind as P), ("index", change_index as P)]);

    methods(class("NSDictionary"), &[
        ("keyEnumerator", keys as P),
        ("objectEnumerator", values as P),
        ("allKeysForObject:", keys_for as P),
        ("objectsForKeys:notFoundMarker:", objects_for as P),
        ("getObjects:andKeys:", get_all_pairs as P),
        ("getObjects:andKeys:count:", get_pairs as P),
        ("keysSortedByValueUsingSelector:", keys_sorted_selector as P),
        ("keysSortedByValueUsingComparator:", keys_sorted_block as P),
        ("keysSortedByValueWithOptions:usingComparator:", keys_sorted_options as P),
        ("keysOfEntriesPassingTest:", keys_passing as P),
        ("keysOfEntriesWithOptions:passingTest:", keys_passing_with as P),
        ("descriptionInStringsFileFormat", strings_file as P),
        ("initWithDictionary:copyItems:", init_dictionary_copying as P),
        ("initWithObjects:forKeys:", init_dictionary_lists as P),
    ]);
    methods(class("NSDictionary"), attributes!(
        "fileOwnerAccountName" "NSFileOwnerAccountName" "", "fileGroupOwnerAccountName" "NSFileGroupOwnerAccountName" "",
        "fileOwnerAccountID" "NSFileOwnerAccountID" "", "fileGroupOwnerAccountID" "NSFileGroupOwnerAccountID" "",
        "fileSystemNumber" "NSFileSystemNumber" "integerValue", "fileSystemFileNumber" "NSFileSystemFileNumber" "integerValue",
        "fileExtensionHidden" "NSFileExtensionHidden" "boolValue", "fileIsImmutable" "NSFileImmutable" "boolValue", "fileIsAppendOnly" "NSFileAppendOnly" "boolValue",
        "fileHFSCreatorCode" "NSFileHFSCreatorCode" "integerValue", "fileHFSTypeCode" "NSFileHFSTypeCode" "integerValue"
    ));
    class_methods(class("NSDictionary"), &[("dictionaryWithObjects:forKeys:", dictionary_lists as P), ("sharedKeySetForKeys:", shared_keys as P)]);
    methods(class("NSMutableDictionary"), &[("removeObjectsForKeys:", remove_keys as P), ("setDictionary:", set_dictionary as P)]);
    class_methods(class("NSMutableDictionary"), &[("dictionaryWithSharedKeySet:", with_shared_keys as P)]);

    methods(class("NSSet"), &[
        ("setByAddingObject:", and_object as P),
        ("setByAddingObjectsFromSet:", and_all as P),
        ("setByAddingObjectsFromArray:", and_all as P),
        ("enumerateObjectsWithOptions:usingBlock:", each_with_options as P),
        ("objectsPassingTest:", objects_passing as P),
        ("objectsWithOptions:passingTest:", objects_passing_with as P),
        ("initWithSet:", init_set as P),
        ("initWithSet:copyItems:", init_set_copying as P),
        ("initWithObjects:count:", init_with as P),
    ]);
    class_methods(class("NSSet"), &[("setWithSet:", set_with_set as P)]);
    methods(class("NSMutableSet"), &[
        ("addObjectsFromArray:", add_all as P),
        ("unionSet:", add_all as P),
        ("minusSet:", take_all as P),
        ("intersectSet:", keep_common as P),
        ("setSet:", set_array as P),
        ("initWithCapacity:", init_empty as P),
        ("filterUsingPredicate:", filter as P),
    ]);
    let o = class("NSOrderedSet");
    methods(o, &[("sortedArrayUsingComparator:", sorted_by_block as P), ("filteredOrderedSetUsingPredicate:", filtered_ordered as P), ("initWithObjects:count:", init_with as P)]);
    class_methods(o, &[("orderedSetWithObjects:count:", class_with as P)]);
    methods(class("NSMutableOrderedSet"), &[("insertObjects:atIndexes:", insert_at as P), ("sortUsingDescriptors:", sort_ordered as P), ("filterUsingPredicate:", filter as P), ("applyDifference:", apply_difference as P)]);
    methods(class("NSHashTable"), &[("intersectsHashTable:", table_intersects as P), ("unionHashTable:", table_union as P), ("minusHashTable:", table_minus as P), ("intersectHashTable:", table_common as P)]);
    methods(class("NSIndexSet"), &[("enumerateRangesWithOptions:usingBlock:", ranges_with as P), ("indexesWithOptions:passingTest:", index_set_passing as P)]);
    methods(class("NSPointerArray"), &[("setCount:", set_count as P)]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_objc::selector::intern_sel;

    fn words(s: &str) -> Id {
        array(s.split_whitespace().map(text).collect())
    }
    fn said(o: Id) -> String {
        string(send(array(members(o)), "componentsJoinedByString:", &[text(" ") as usize])).unwrap()
    }
    extern "C" fn by_length(a: Id, b: Id, _: usize) -> isize {
        string(a).unwrap().len() as isize - string(b).unwrap().len() as isize
    }

    #[test]
    fn lists_differ_sort_and_are_walked() {
        crate::init_foundation_classes();
        let (old, new) = (words("a b c d e"), words("a x c e f"));
        let d = send(new, "differenceFromArray:", &[old as usize]);
        assert_eq!(said(send(old, "arrayByApplyingDifference:", &[d as usize])), "a x c e f");
        assert_eq!(list(send(d, "removals", &[])).len(), 2);
        let sorted = send(words("ccc a bb"), "sortedArrayUsingFunction:context:", &[by_length as *const () as usize, 0]);
        assert_eq!(said(sorted), "a bb ccc");
        let e = send(old, "reverseObjectEnumerator", &[]);
        assert_eq!(said(send(e, "allObjects", &[])), "e d c b a");
        let m = objc_autorelease(send(old, "mutableCopy", &[]));
        replace_range(m, std::ptr::null(), NSRange { location: 1, length: 3 }, words("1 2"));
        assert_eq!(said(m), "a 1 2 e");
        let s = send(send(class("NSMutableSet"), "alloc", &[]), "initWithSet:", &[send(class("NSSet"), "setWithArray:", &[old as usize]) as usize]);
        send(s, "intersectSet:", &[send(class("NSSet"), "setWithArray:", &[new as usize]) as usize]);
        assert_eq!(send(s, "count", &[]) as usize, 3);
        let dict = send(class("NSDictionary"), "dictionaryWithObjects:forKeys:", &[words("z y x") as usize, words("1 2 3") as usize]);
        assert_eq!(said(send(dict, "keysSortedByValueUsingSelector:", &[intern_sel("compare:") as usize])), "3 2 1");
        assert_eq!(string(send(send(dict, "keyEnumerator", &[]), "nextObject", &[])).unwrap().len(), 1);
    }
}
