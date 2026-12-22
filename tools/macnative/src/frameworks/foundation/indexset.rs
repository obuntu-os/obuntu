//! NSIndexSet / NSMutableIndexSet: a sorted set of unsigned integers kept as disjoint,
//! ascending ranges (so `[0, 10^9)` costs one entry).

use super::super::objc;
use super::support::*;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

/// NSNotFound.
const NOT_FOUND: u64 = i64::MAX as u64;
/// NSEnumerationReverse.
const REVERSE: u64 = 1 << 1;

pub fn register() {
    let _ = Class::new("NSIndexSet", "NSObject")
        .meta("indexSet", is_empty_set as *const (), "@@:")
        .meta("indexSetWithIndex:", is_with_index as *const (), "@@:Q")
        .meta("indexSetWithIndexesInRange:", is_with_range as *const (), "@@:{_NSRange=QQ}")
        .meta("indexSetWithIndexSet:", is_with_set as *const (), "@@:@")
        .inst("init", is_init as *const (), "@@:")
        .inst("initWithIndex:", is_init_index as *const (), "@@:Q")
        .inst("initWithIndexesInRange:", is_init_range as *const (), "@@:{_NSRange=QQ}")
        .inst("initWithIndexSet:", is_init_set as *const (), "@@:@")
        .inst("count", is_count as *const (), "Q@:")
        .inst("firstIndex", is_first as *const (), "Q@:")
        .inst("lastIndex", is_last as *const (), "Q@:")
        .inst("indexGreaterThanIndex:", is_gt as *const (), "Q@:Q")
        .inst("indexGreaterThanOrEqualToIndex:", is_ge as *const (), "Q@:Q")
        .inst("indexLessThanIndex:", is_lt as *const (), "Q@:Q")
        .inst("indexLessThanOrEqualToIndex:", is_le as *const (), "Q@:Q")
        .inst("containsIndex:", is_contains as *const (), "B@:Q")
        .inst("containsIndexesInRange:", is_contains_range as *const (), "B@:{_NSRange=QQ}")
        .inst("containsIndexes:", is_contains_set as *const (), "B@:@")
        .inst("intersectsIndexesInRange:", is_intersects as *const (), "B@:{_NSRange=QQ}")
        .inst("countOfIndexesInRange:", is_count_in as *const (), "Q@:{_NSRange=QQ}")
        .inst("getIndexes:maxCount:inIndexRange:", is_get as *const (), "Q@:^QQ^{_NSRange=QQ}")
        .inst("enumerateIndexesUsingBlock:", is_enum as *const (), "v@:@?")
        .inst("enumerateIndexesWithOptions:usingBlock:", is_enum_opts as *const (), "v@:Q@?")
        .inst("enumerateRangesUsingBlock:", is_enum_ranges as *const (), "v@:@?")
        .inst("enumerateRangesWithOptions:usingBlock:", is_enum_ranges_opts as *const (), "v@:Q@?")
        .inst("indexPassingTest:", is_index_passing as *const (), "Q@:@?")
        .inst("indexesPassingTest:", is_indexes_passing as *const (), "@@:@?")
        .inst("isEqualToIndexSet:", is_equal as *const (), "B@:@")
        .inst("isEqual:", is_equal as *const (), "B@:@")
        .inst("hash", is_hash as *const (), "Q@:")
        .inst("copy", is_copy as *const (), "@@:")
        .inst("copyWithZone:", is_copy_z as *const (), "@@:^v")
        .inst("mutableCopy", is_mut_copy as *const (), "@@:")
        .inst("mutableCopyWithZone:", is_mut_copy_z as *const (), "@@:^v")
        .inst("description", is_desc as *const (), "@@:")
        .inst("dealloc", is_dealloc as *const (), "v@:");
    let _ = Class::new("NSMutableIndexSet", "NSIndexSet")
        .inst("addIndex:", is_add as *const (), "v@:Q")
        .inst("addIndexesInRange:", is_add_range as *const (), "v@:{_NSRange=QQ}")
        .inst("addIndexes:", is_add_set as *const (), "v@:@")
        .inst("removeIndex:", is_remove as *const (), "v@:Q")
        .inst("removeIndexesInRange:", is_remove_range as *const (), "v@:{_NSRange=QQ}")
        .inst("removeIndexes:", is_remove_set as *const (), "v@:@")
        .inst("removeAllIndexes", is_clear as *const (), "v@:")
        .inst("shiftIndexesStartingAtIndex:by:", is_shift as *const (), "v@:Qq");
}

/// Disjoint ranges `(start, end)` (end exclusive), ascending.
type Ranges = Vec<(u64, u64)>;
static SETS: LazyLock<Mutex<HashMap<u64, Ranges>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The ranges of an index set (empty for nil or an unknown object).
pub fn ranges_of(set: u64) -> Ranges {
    SETS.lock().unwrap_or_else(|e| e.into_inner()).get(&set).cloned().unwrap_or_default()
}
/// Every index of `set`, ascending.
pub fn indexes_of(set: u64) -> Vec<u64> {
    ranges_of(set).into_iter().flat_map(|(s, e)| s..e).collect()
}
fn store(set: u64, r: Ranges) {
    SETS.lock().unwrap_or_else(|e| e.into_inner()).insert(set, r);
}
fn edit(set: u64, f: impl FnOnce(&mut Ranges)) {
    let mut g = SETS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(set).or_default());
}

fn add(r: &mut Ranges, start: u64, end: u64) {
    if start >= end {
        return;
    }
    let (mut s, mut e) = (start, end);
    let mut out = Vec::with_capacity(r.len() + 1);
    let mut placed = false;
    for &(a, b) in r.iter() {
        if b < s {
            out.push((a, b));
        } else if a > e {
            if !placed {
                out.push((s, e));
                placed = true;
            }
            out.push((a, b));
        } else {
            s = s.min(a);
            e = e.max(b);
        }
    }
    if !placed {
        out.push((s, e));
    }
    *r = out;
}
fn remove(r: &mut Ranges, start: u64, end: u64) {
    if start >= end {
        return;
    }
    let mut out = Vec::with_capacity(r.len() + 1);
    for &(a, b) in r.iter() {
        if b <= start || a >= end {
            out.push((a, b));
            continue;
        }
        if a < start {
            out.push((a, start));
        }
        if b > end {
            out.push((end, b));
        }
    }
    *r = out;
}
fn range_end(loc: u64, len: u64) -> u64 {
    loc.saturating_add(len)
}
fn count(r: &Ranges) -> u64 {
    r.iter().map(|(a, b)| b - a).sum()
}
fn contains(r: &Ranges, i: u64) -> bool {
    r.iter().any(|&(a, b)| a <= i && i < b)
}
fn first_ge(r: &Ranges, i: u64) -> u64 {
    r.iter().find(|&&(_, b)| b > i).map(|&(a, _)| a.max(i)).unwrap_or(NOT_FOUND)
}
fn last_le(r: &Ranges, i: u64) -> u64 {
    r.iter().rev().find(|&&(a, _)| a <= i).map(|&(_, b)| (b - 1).min(i)).unwrap_or(NOT_FOUND)
}

fn new_set(cls: &str, r: Ranges) -> u64 {
    let obj = unsafe { objc::msg_send(class(cls), "alloc", &[]) };
    store(obj, r);
    obj
}

unsafe extern "C" fn is_empty_set(cls: u64, _: u64) -> u64 {
    let obj = objc::msg_send(cls, "alloc", &[]);
    autorelease(is_init(obj, 0))
}
unsafe extern "C" fn is_with_index(cls: u64, _: u64, i: u64) -> u64 {
    let obj = objc::msg_send(cls, "alloc", &[]);
    autorelease(is_init_index(obj, 0, i))
}
unsafe extern "C" fn is_with_range(cls: u64, _: u64, r: NSRange) -> u64 {
    let obj = objc::msg_send(cls, "alloc", &[]);
    autorelease(is_init_range(obj, 0, r))
}
unsafe extern "C" fn is_with_set(cls: u64, _: u64, other: u64) -> u64 {
    let obj = objc::msg_send(cls, "alloc", &[]);
    autorelease(is_init_set(obj, 0, other))
}
unsafe extern "C" fn is_init(this: u64, _: u64) -> u64 {
    store(this, Vec::new());
    this
}
unsafe extern "C" fn is_init_index(this: u64, _: u64, i: u64) -> u64 {
    let mut r = Vec::new();
    if i != NOT_FOUND {
        add(&mut r, i, i + 1);
    }
    store(this, r);
    this
}
unsafe extern "C" fn is_init_range(this: u64, _: u64, rg: NSRange) -> u64 {
    let mut r = Vec::new();
    add(&mut r, rg.location, range_end(rg.location, rg.length));
    store(this, r);
    this
}
unsafe extern "C" fn is_init_set(this: u64, _: u64, other: u64) -> u64 {
    store(this, ranges_of(other));
    this
}
unsafe extern "C" fn is_count(this: u64, _: u64) -> u64 {
    count(&ranges_of(this))
}
unsafe extern "C" fn is_first(this: u64, _: u64) -> u64 {
    ranges_of(this).first().map(|r| r.0).unwrap_or(NOT_FOUND)
}
unsafe extern "C" fn is_last(this: u64, _: u64) -> u64 {
    ranges_of(this).last().map(|r| r.1 - 1).unwrap_or(NOT_FOUND)
}
unsafe extern "C" fn is_gt(this: u64, _: u64, i: u64) -> u64 {
    if i == u64::MAX { NOT_FOUND } else { first_ge(&ranges_of(this), i + 1) }
}
unsafe extern "C" fn is_ge(this: u64, _: u64, i: u64) -> u64 {
    first_ge(&ranges_of(this), i)
}
unsafe extern "C" fn is_lt(this: u64, _: u64, i: u64) -> u64 {
    if i == 0 { NOT_FOUND } else { last_le(&ranges_of(this), i - 1) }
}
unsafe extern "C" fn is_le(this: u64, _: u64, i: u64) -> u64 {
    last_le(&ranges_of(this), i)
}
unsafe extern "C" fn is_contains(this: u64, _: u64, i: u64) -> u8 {
    u8::from(contains(&ranges_of(this), i))
}
unsafe extern "C" fn is_contains_range(this: u64, _: u64, rg: NSRange) -> u8 {
    let end = range_end(rg.location, rg.length);
    u8::from(rg.length == 0 || ranges_of(this).iter().any(|&(a, b)| a <= rg.location && end <= b))
}
unsafe extern "C" fn is_contains_set(this: u64, _: u64, other: u64) -> u8 {
    let mine = ranges_of(this);
    u8::from(ranges_of(other).iter().all(|&(s, e)| mine.iter().any(|&(a, b)| a <= s && e <= b)))
}
unsafe extern "C" fn is_intersects(this: u64, _: u64, rg: NSRange) -> u8 {
    let end = range_end(rg.location, rg.length);
    u8::from(ranges_of(this).iter().any(|&(a, b)| a < end && rg.location < b))
}
unsafe extern "C" fn is_count_in(this: u64, _: u64, rg: NSRange) -> u64 {
    let end = range_end(rg.location, rg.length);
    ranges_of(this).iter().map(|&(a, b)| b.min(end).saturating_sub(a.max(rg.location))).sum()
}
/// Copies up to `max` indexes inside `*range` into `buf`, then narrows `*range` to what is left.
unsafe extern "C" fn is_get(this: u64, _: u64, buf: *mut u64, max: u64, range: *mut NSRange) -> u64 {
    let (lo, hi) = if range.is_null() { (0, u64::MAX) } else { ((*range).location, range_end((*range).location, (*range).length)) };
    let mut n = 0u64;
    let mut next = hi;
    'outer: for (a, b) in ranges_of(this) {
        let (s, e) = (a.max(lo), b.min(hi));
        let mut i = s;
        while i < e {
            if n == max {
                next = i;
                break 'outer;
            }
            if !buf.is_null() {
                *buf.add(n as usize) = i;
            }
            n += 1;
            i += 1;
        }
    }
    if !range.is_null() {
        (*range).location = next;
        (*range).length = hi - next;
    }
    n
}

unsafe fn block_fn<T>(block: u64) -> Option<T> {
    if block == 0 {
        return None;
    }
    let invoke = *((block as *const u64).add(2));
    if invoke == 0 {
        return None;
    }
    let invoke = crate::rosetta::bridge::ensure_host_callable(invoke);
    Some(std::mem::transmute_copy::<u64, T>(&invoke))
}

unsafe extern "C" fn is_enum(this: u64, cmd: u64, block: u64) {
    is_enum_opts(this, cmd, 0, block);
}
unsafe extern "C" fn is_enum_opts(this: u64, _: u64, opts: u64, block: u64) {
    let Some(f) = block_fn::<unsafe extern "C" fn(u64, u64, *mut u8)>(block) else { return };
    let mut all = indexes_of(this);
    if opts & REVERSE != 0 {
        all.reverse();
    }
    let mut stop = 0u8;
    for i in all {
        f(block, i, &mut stop);
        if stop != 0 {
            break;
        }
    }
}
unsafe extern "C" fn is_enum_ranges(this: u64, cmd: u64, block: u64) {
    is_enum_ranges_opts(this, cmd, 0, block);
}
unsafe extern "C" fn is_enum_ranges_opts(this: u64, _: u64, opts: u64, block: u64) {
    let Some(f) = block_fn::<unsafe extern "C" fn(u64, NSRange, *mut u8)>(block) else { return };
    let mut all = ranges_of(this);
    if opts & REVERSE != 0 {
        all.reverse();
    }
    let mut stop = 0u8;
    for (a, b) in all {
        f(block, NSRange::new(a, b - a), &mut stop);
        if stop != 0 {
            break;
        }
    }
}
unsafe extern "C" fn is_index_passing(this: u64, _: u64, block: u64) -> u64 {
    let Some(f) = block_fn::<unsafe extern "C" fn(u64, u64, *mut u8) -> u8>(block) else { return NOT_FOUND };
    let mut stop = 0u8;
    for i in indexes_of(this) {
        if f(block, i, &mut stop) != 0 {
            return i;
        }
        if stop != 0 {
            break;
        }
    }
    NOT_FOUND
}
unsafe extern "C" fn is_indexes_passing(this: u64, _: u64, block: u64) -> u64 {
    let mut out = Vec::new();
    if let Some(f) = block_fn::<unsafe extern "C" fn(u64, u64, *mut u8) -> u8>(block) {
        let mut stop = 0u8;
        for i in indexes_of(this) {
            if f(block, i, &mut stop) != 0 {
                add(&mut out, i, i + 1);
            }
            if stop != 0 {
                break;
            }
        }
    }
    autorelease(new_set("NSIndexSet", out))
}
unsafe extern "C" fn is_equal(this: u64, _: u64, other: u64) -> u8 {
    if this == other {
        return 1;
    }
    if other == 0 || !inherits(objc::object_get_class(other), "NSIndexSet") {
        return 0;
    }
    u8::from(ranges_of(this) == ranges_of(other))
}
unsafe extern "C" fn is_hash(this: u64, _: u64) -> u64 {
    ranges_of(this).iter().fold(count(&ranges_of(this)), |h, &(a, b)| h.wrapping_mul(31).wrapping_add(a ^ (b << 7)))
}
unsafe extern "C" fn is_copy(this: u64, _: u64) -> u64 {
    new_set("NSIndexSet", ranges_of(this))
}
unsafe extern "C" fn is_copy_z(this: u64, cmd: u64, _z: u64) -> u64 {
    is_copy(this, cmd)
}
unsafe extern "C" fn is_mut_copy(this: u64, _: u64) -> u64 {
    new_set("NSMutableIndexSet", ranges_of(this))
}
unsafe extern "C" fn is_mut_copy_z(this: u64, cmd: u64, _z: u64) -> u64 {
    is_mut_copy(this, cmd)
}
unsafe extern "C" fn is_desc(this: u64, _: u64) -> u64 {
    let parts: Vec<String> = ranges_of(this).iter().map(|&(a, b)| if b - a == 1 { format!("{a}") } else { format!("{a}-{}", b - 1) }).collect();
    let r = ranges_of(this);
    ns(&format!("<{}: {:#x}>[number of indexes: {} (in {} ranges), indexes: ({})]", objc::class_name_of_object(this), this, count(&r), r.len(), parts.join(" ")))
}
unsafe extern "C" fn is_dealloc(this: u64, _: u64) {
    SETS.lock().unwrap_or_else(|e| e.into_inner()).remove(&this);
    objc::call_super_dealloc(this, is_dealloc as *const ());
}
unsafe extern "C" fn is_add(this: u64, _: u64, i: u64) {
    if i != NOT_FOUND {
        edit(this, |r| add(r, i, i + 1));
    }
}
unsafe extern "C" fn is_add_range(this: u64, _: u64, rg: NSRange) {
    edit(this, |r| add(r, rg.location, range_end(rg.location, rg.length)));
}
unsafe extern "C" fn is_add_set(this: u64, _: u64, other: u64) {
    let o = ranges_of(other);
    edit(this, |r| {
        for (a, b) in o {
            add(r, a, b);
        }
    });
}
unsafe extern "C" fn is_remove(this: u64, _: u64, i: u64) {
    edit(this, |r| remove(r, i, i.saturating_add(1)));
}
unsafe extern "C" fn is_remove_range(this: u64, _: u64, rg: NSRange) {
    edit(this, |r| remove(r, rg.location, range_end(rg.location, rg.length)));
}
unsafe extern "C" fn is_remove_set(this: u64, _: u64, other: u64) {
    let o = ranges_of(other);
    edit(this, |r| {
        for (a, b) in o {
            remove(r, a, b);
        }
    });
}
unsafe extern "C" fn is_clear(this: u64, _: u64) {
    store(this, Vec::new());
}
/// Moves every index at or after `start` by `delta`; a negative shift first drops the indexes
/// it would move onto (`[start + delta, start)`).
unsafe extern "C" fn is_shift(this: u64, _: u64, start: u64, delta: i64) {
    edit(this, |r| {
        if delta < 0 {
            let gap = delta.unsigned_abs();
            remove(r, start.saturating_sub(gap), start);
        }
        let mut out = Vec::with_capacity(r.len() + 1);
        for &(a, b) in r.iter() {
            let shift = |x: u64| if delta < 0 { x.saturating_sub(delta.unsigned_abs()) } else { x.saturating_add(delta as u64) };
            if b <= start {
                out.push((a, b));
            } else if a >= start {
                out.push((shift(a), shift(b)));
            } else {
                out.push((a, start));
                out.push((shift(start), shift(b)));
            }
        }
        let mut merged = Vec::new();
        for (a, b) in out {
            add(&mut merged, a, b);
        }
        *r = merged;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_merge_and_split() {
        let mut r = Vec::new();
        add(&mut r, 5, 8);
        add(&mut r, 1, 2);
        add(&mut r, 8, 10);
        assert_eq!(r, vec![(1, 2), (5, 10)]);
        remove(&mut r, 6, 7);
        assert_eq!(r, vec![(1, 2), (5, 6), (7, 10)]);
        assert_eq!(count(&r), 5);
        assert_eq!(first_ge(&r, 2), 5);
        assert_eq!(last_le(&r, 6), 5);
        assert_eq!(first_ge(&r, 10), NOT_FOUND);
    }
}
