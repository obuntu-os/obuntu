//! What every `Sequence` can do besides being iterated: `filter`, `flatMap`, `reduce`, ...
//!
//! The methods get the sequence's address as `self`, their own arguments, then the types
//! (`Self` first) and their conformances. Elements go to closures by address.

use crate::combine::core::Val;
use crate::combine::sources::{sequence_element, sequence_iter, SequenceIter};
use crate::rt::*;
use crate::swiftcc::SwiftFrame;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::c_void;

/// A closure argument, borrowed for the call.
#[derive(Clone, Copy)]
struct Body(u64, u64);
impl Body {
    fn at(f: &SwiftFrame, i: usize) -> Body {
        Body(f.arg(i), f.arg(i + 1))
    }
    /// Its direct result, or the error (+1) it threw.
    fn call(self, args: &[u64]) -> Result<u64, u64> {
        self.fill(args, 0)
    }
    fn fill(self, args: &[u64], to: u64) -> Result<u64, u64> {
        let r = call(self.0, self.1, to, args);
        if r.error != 0 { Err(r.error) } else { Ok(r.ints[0]) }
    }
    fn holds(self, args: &[u64]) -> Result<bool, u64> {
        self.call(args).map(|b| b & 1 != 0)
    }
}

/// A Swift array being filled.
struct Building {
    array: u64,
    element: u64,
}
impl Building {
    fn new(element: u64) -> Building {
        Building { array: crate::stdlib::empty_array_storage_ptr() as u64, element }
    }
    fn push(&mut self, v: Val) {
        let slot = &mut self.array as *mut u64 as u64;
        v.consume(|p| crate::collections::array_append(slot, p, self.element as *const c_void));
    }
    fn of(element: u64, values: impl IntoIterator<Item = Val>) -> u64 {
        let mut b = Building::new(element);
        values.into_iter().for_each(|v| b.push(v));
        b.array
    }
}

/// The elements of `self`, whose type is argument `ty` and conformance argument `wt`.
fn elements(f: &SwiftFrame, ty: usize, wt: usize) -> SequenceIter {
    sequence_iter(f.self_, f.arg(ty), f.arg(wt))
}
/// Finishes with an array, or by throwing.
fn give(f: &mut SwiftFrame, r: Result<u64, u64>) {
    match r {
        Ok(v) => f.ret1(v),
        Err(e) => f.error = e,
    }
}
/// Finishes with an optional element in the indirect result.
fn give_optional(f: &mut SwiftFrame, element: u64, r: Result<Option<Val>, u64>) {
    match r {
        Ok(found) => {
            let nil = found.is_none();
            if let Some(v) = found {
                v.move_into(f.indirect);
            }
            store_nil(element, f.indirect, nil);
        }
        Err(e) => f.error = e,
    }
}

fn filter(all: SequenceIter, element: u64, keep: Body) -> Result<u64, u64> {
    let mut out = Building::new(element);
    for v in all {
        if keep.holds(&[v.p()])? {
            out.push(v);
        }
    }
    Ok(out.array)
}
fn compact_map(all: SequenceIter, to: u64, body: Body) -> Result<u64, u64> {
    let mut out = Building::new(to);
    let slot = Slot::new(optional_of(to));
    for v in all {
        body.fill(&[v.p()], slot.0)?;
        if !is_nil(to, slot.0) {
            out.push(Val::take(to, slot.0));
        }
    }
    Ok(out.array)
}
fn flat_map(all: SequenceIter, segment: u64, table: u64, body: Body) -> Result<u64, u64> {
    let mut out = Building::new(sequence_element(segment, table));
    for v in all {
        let part = Val::try_make(segment, |p| body.fill(&[v.p()], p).map(|_| ()))?;
        sequence_iter(part.p(), segment, table).for_each(|e| out.push(e));
    }
    Ok(out.array)
}
/// Uninitialized room for a value.
struct Slot(u64);
impl Slot {
    fn new(ty: u64) -> Slot {
        Slot(alloc(size_of(ty).max(1), align_mask_of(ty)))
    }
}
impl Drop for Slot {
    fn drop(&mut self) {
        dealloc(self.0);
    }
}

/// Sorts, keeping the order of equal elements. The first error stops the comparing.
fn sort(mut all: Vec<Val>, before: Body) -> Result<Vec<Val>, u64> {
    let mut failed = None;
    // An app's order may contradict itself, which must not end the program.
    let sorted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        all.sort_by(|a, b| {
            let mut less = |x: &Val, y: &Val| {
                failed.is_none() && before.holds(&[x.p(), y.p()]).unwrap_or_else(|e| {
                    failed = Some(e);
                    false
                })
            };
            if less(a, b) {
                Ordering::Less
            } else if less(b, a) {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        });
    }));
    match failed {
        Some(e) => Err(e),
        None if sorted.is_err() => fatal("a sort order contradicts itself"),
        None => Ok(all),
    }
}
/// The least element, or the greatest. Of equals the first is the least, and the greatest.
fn extreme(all: SequenceIter, before: Body, greatest: bool) -> Result<Option<Val>, u64> {
    let mut best: Option<Val> = None;
    for v in all {
        let better = match &best {
            None => true,
            Some(b) if greatest => before.holds(&[b.p(), v.p()])?,
            Some(b) => before.holds(&[v.p(), b.p()])?,
        };
        if better {
            best = Some(v);
        }
    }
    Ok(best)
}

macro_rules! methods {
    ($($symbol:literal, $entry:ident, $body:ident, |$f:ident| $e:expr;)*) => {
        $(
            extern "C" fn $body($f: &mut SwiftFrame) {
                $e
            }
            crate::swift_entry!($entry, $body);
        )*
        pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
            syms.extend([$((concat!("_$sSTsE", $symbol), crate::swift_entry_addr!($entry))),*]);
        }
    };
}
methods! {
    "6filterySay7ElementQzGSbACKXEKF", obuntu_aot_st_filter, b_filter, |f| {
        let r = filter(elements(f, 2, 3), sequence_element(f.arg(2), f.arg(3)), Body::at(f, 0));
        give(f, r);
    };
    "10compactMapySayqd__Gqd__Sg7ElementQzKXEKlF", obuntu_aot_st_compact_map, b_compact, |f| {
        let r = compact_map(elements(f, 2, 4), f.arg(3), Body::at(f, 0));
        give(f, r);
    };
    "7flatMapySay7ElementQyd__Gqd__ABQzKXEKSTRd__lF", obuntu_aot_st_flat_map, b_flat, |f| {
        let r = flat_map(elements(f, 2, 4), f.arg(3), f.arg(5), Body::at(f, 0));
        give(f, r);
    };
    "7forEachyyy7ElementQzKXEKF", obuntu_aot_st_for_each, b_for_each, |f| {
        let body = Body::at(f, 0);
        if let Err(e) = elements(f, 2, 3).try_for_each(|v| body.call(&[v.p()]).map(|_| ())) {
            f.error = e;
        }
    };
    "8contains5whereS2b7ElementQzKXE_tKF", obuntu_aot_st_contains, b_contains, |f| {
        let r = find(elements(f, 2, 3), Body::at(f, 0), true).map(|v| v.is_some() as u64);
        give(f, r);
    };
    "10allSatisfyyS2b7ElementQzKXEKF", obuntu_aot_st_all, b_all, |f| {
        let r = find(elements(f, 2, 3), Body::at(f, 0), false).map(|v| v.is_none() as u64);
        give(f, r);
    };
    "5first5where7ElementQzSgSbADKXE_tKF", obuntu_aot_st_first, b_first, |f| {
        let r = find(elements(f, 2, 3), Body::at(f, 0), true);
        give_optional(f, sequence_element(f.arg(2), f.arg(3)), r);
    };
    "6sorted2bySay7ElementQzGSbAD_ADtKXE_tKF", obuntu_aot_st_sorted, b_sorted, |f| {
        let element = sequence_element(f.arg(2), f.arg(3));
        let r = sort(elements(f, 2, 3).collect(), Body::at(f, 0)).map(|v| Building::of(element, v));
        give(f, r);
    };
    "3min2by7ElementQzSgSbAD_ADtKXE_tKF", obuntu_aot_st_min, b_min, |f| {
        let r = extreme(elements(f, 2, 3), Body::at(f, 0), false);
        give_optional(f, sequence_element(f.arg(2), f.arg(3)), r);
    };
    "3max2by7ElementQzSgSbAD_ADtKXE_tKF", obuntu_aot_st_max, b_max, |f| {
        let r = extreme(elements(f, 2, 3), Body::at(f, 0), true);
        give_optional(f, sequence_element(f.arg(2), f.arg(3)), r);
    };
    "8reversedSay7ElementQzGyF", obuntu_aot_st_reversed, b_reversed, |f| {
        let element = sequence_element(f.arg(0), f.arg(1));
        f.ret1(Building::of(element, elements(f, 0, 1).collect::<Vec<_>>().into_iter().rev()));
    };
    "8dropLastySay7ElementQzGSiF", obuntu_aot_st_drop_last, b_drop_last, |f| {
        let mut all: Vec<Val> = elements(f, 1, 2).collect();
        let left = all.len().saturating_sub(f.arg(0) as usize);
        all.truncate(left);
        f.ret1(Building::of(sequence_element(f.arg(1), f.arg(2)), all));
    };
    // reduce(_:_:): arg0 = &initial, arg1-2 = closure, arg3 = Self, arg4 = Result
    "6reduceyqd__qd___qd__qd___7ElementQztKXEtKlF", obuntu_aot_st_reduce, b_reduce, |f| {
        let (body, ty) = (Body::at(f, 1), f.arg(4));
        let mut so_far = Val::copy(ty, f.arg(0));
        for v in elements(f, 3, 5) {
            match Val::try_make(ty, |p| body.fill(&[so_far.p(), v.p()], p).map(|_| ())) {
                Ok(next) => so_far = next,
                Err(e) => {
                    f.error = e;
                    return;
                }
            }
        }
        so_far.move_into(f.indirect);
    };
    // reduce(into:_:): the same, changing the result in place (+1)
    "6reduce4into_qd__qd__n_yqd__z_7ElementQztKXEtKlF", obuntu_aot_st_reduce_into, b_reduce_into, |f| {
        let body = Body::at(f, 1);
        let result = Val::take(f.arg(4), f.arg(0));
        for v in elements(f, 3, 5) {
            if let Err(e) = body.call(&[result.p(), v.p()]) {
                f.error = e;
                return;
            }
        }
        result.move_into(f.indirect);
    };
}
/// The first element for which `test` gives `wanted`.
fn find(all: SequenceIter, test: Body, wanted: bool) -> Result<Option<Val>, u64> {
    for v in all {
        if test.holds(&[v.p()])? == wanted {
            return Ok(Some(v));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::combine::types::swift_closure;

    /// Calls a method of `[1, 2, 3, 4]` with `args`, then the types and conformances.
    fn on_numbers(entry: usize, args: &[u64], more: &[u64], out: u64) -> crate::swiftcc::SwiftReturn {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        let int = known_type("Si");
        let numbers = Building::of(int, [1u64, 2, 3, 4].map(|v| Val::make(int, |p| wr64(p, v))));
        let array = array_of(int);
        let mut all = args.to_vec();
        all.push(array);
        all.extend(more);
        all.push(conforms(array, known_protocol("ST")));
        call(entry as u64, &numbers as *const u64 as u64, out, &all)
    }
    fn ints(array: u64) -> Vec<u64> {
        (0..rd64(array + 16)).map(|i| rd64(array + 32 + 8 * i)).collect()
    }

    #[test]
    fn filter_sort_and_reduce_numbers() {
        let (even, even_ctx) = swift_closure(|f| f.ret1((rd64(f.arg(0)) % 2 == 0) as u64));
        assert_eq!(ints(on_numbers(crate::swift_entry_addr!(obuntu_aot_st_filter), &[even, even_ctx], &[], 0).ints[0]), [2, 4]);
        let (down, down_ctx) = swift_closure(|f| f.ret1((rd64(f.arg(0)) > rd64(f.arg(1))) as u64));
        assert_eq!(ints(on_numbers(crate::swift_entry_addr!(obuntu_aot_st_sorted), &[down, down_ctx], &[], 0).ints[0]), [4, 3, 2, 1]);
        let (add, add_ctx) = swift_closure(|f| wr64(f.indirect, rd64(f.arg(0)) + rd64(f.arg(1))));
        let (start, mut sum) = (10u64, 0u64);
        let int = known_type("Si");
        on_numbers(crate::swift_entry_addr!(obuntu_aot_st_reduce), &[&start as *const u64 as u64, add, add_ctx], &[int], &mut sum as *mut u64 as u64);
        assert_eq!(sum, 20);
    }

    #[test]
    fn an_error_from_the_closure_is_passed_on() {
        let (fail, ctx) = swift_closure(|f| f.error = 0x1230);
        assert_eq!(on_numbers(crate::swift_entry_addr!(obuntu_aot_st_for_each), &[fail, ctx], &[], 0).error, 0x1230);
    }
}
