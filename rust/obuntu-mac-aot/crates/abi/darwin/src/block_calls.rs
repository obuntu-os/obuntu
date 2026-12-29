//! The C library's functions that take a block where the older ones take a function.

use crate::guest_call::call_c;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::{c_int, c_void};

/// Calls a block; its code is the third word.
fn call(block: *const c_void, args: &[u64]) -> u64 {
    let mut all = [block as u64, 0, 0, 0];
    all[1..=args.len()].copy_from_slice(args);
    // SAFETY: a block the program holds.
    call_c(unsafe { *block.cast::<usize>().add(2) }, &all[..=args.len()])
}
fn compare(block: *const c_void, a: *const u8, b: *const u8) -> Ordering {
    (call(block, &[a as u64, b as u64]) as c_int).cmp(&0)
}

/// Sorts `count` things of `size` bytes, asking `order` about places in the program's memory.
/// Equal ones keep their order, which some of these functions promise and the others may do.
///
/// # Safety
/// `base` must be that many bytes.
pub(crate) unsafe fn sort(base: *mut u8, count: usize, size: usize, mut order: impl FnMut(*const u8, *const u8) -> Ordering) {
    if base.is_null() || size == 0 || count < 2 {
        return;
    }
    // SAFETY: as said above.
    let from = unsafe { std::slice::from_raw_parts(base, count * size) }.to_vec();
    let mut places: Vec<usize> = (0..count).collect();
    let mut room = vec![0usize; count];
    let mut run = 1;
    // Merging never asks for more order than the answers give, so odd answers do no harm.
    while run < count {
        for start in (0..count).step_by(2 * run) {
            let (middle, end) = ((start + run).min(count), (start + 2 * run).min(count));
            let (mut a, mut b) = (start, middle);
            for slot in &mut room[start..end] {
                let at = |i: usize| from[places[i] * size..].as_ptr();
                let first = b == end || a < middle && order(at(a), at(b)) != Ordering::Greater;
                let next = if first { &mut a } else { &mut b };
                *slot = places[*next];
                *next += 1;
            }
        }
        std::mem::swap(&mut places, &mut room);
        run *= 2;
    }
    for (i, &p) in places.iter().enumerate() {
        // SAFETY: as said above.
        unsafe { std::ptr::copy_nonoverlapping(from[p * size..].as_ptr(), base.add(i * size), size) };
    }
}

extern "C" fn qsort_b(base: *mut u8, count: usize, size: usize, block: *const c_void) {
    // SAFETY: the program's table.
    unsafe { sort(base, count, size, |a, b| compare(block, a, b)) };
}
extern "C" fn sort_b(base: *mut u8, count: usize, size: usize, block: *const c_void) -> c_int {
    qsort_b(base, count, size, block);
    0
}
extern "C" fn sort_f(base: *mut u8, count: usize, size: usize, f: usize) -> c_int {
    // SAFETY: the program's table.
    unsafe { sort(base, count, size, |a, b| (call_c(f, &[a as u64, b as u64]) as c_int).cmp(&0)) };
    0
}
/// The function gets the program's own value first.
extern "C" fn qsort_r(base: *mut u8, count: usize, size: usize, own: u64, f: usize) {
    // SAFETY: the program's table.
    unsafe { sort(base, count, size, |a, b| (call_c(f, &[own, a as u64, b as u64]) as c_int).cmp(&0)) };
}
extern "C" fn bsearch_b(key: *const u8, base: *const u8, count: usize, size: usize, block: *const c_void) -> *const u8 {
    let (mut low, mut high) = (0, count);
    while low < high {
        let middle = (low + high) / 2;
        // SAFETY: inside the program's table.
        let at = unsafe { base.add(middle * size) };
        match compare(block, key, at) {
            Ordering::Equal => return at,
            Ordering::Less => high = middle,
            Ordering::Greater => low = middle + 1,
        }
    }
    std::ptr::null()
}
extern "C" fn atexit_b(block: *mut c_void) -> c_int {
    let kept = crate::sync::block_copy(block);
    // SAFETY: as in `call`.
    crate::signals::darwin_cxa_atexit(unsafe { *kept.cast::<usize>().add(2) }, kept as u64, 0)
}

pub fn symbols(syms: &mut HashMap<&'static str, usize>) {
    syms.extend([
        ("_qsort_b", qsort_b as *const () as usize),
        ("_psort_b", qsort_b as *const () as usize),
        ("_qsort_r", qsort_r as *const () as usize),
        ("_psort_r", qsort_r as *const () as usize),
        ("_psort", sort_f as *const () as usize),
        ("_mergesort", sort_f as *const () as usize),
        ("_heapsort", sort_f as *const () as usize),
        ("_mergesort_b", sort_b as *const () as usize),
        ("_heapsort_b", sort_b as *const () as usize),
        ("_bsearch_b", bsearch_b as *const () as usize),
        ("_atexit_b", atexit_b as *const () as usize),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorting_keeps_the_order_of_equal_things() {
        let mut v: Vec<(u32, u32)> = (0..1000).map(|i: u32| (i.wrapping_mul(2654435761) >> 28, i)).collect();
        let mut want = v.clone();
        want.sort_by_key(|x| x.0);
        // SAFETY: the list's own memory.
        unsafe { sort(v.as_mut_ptr().cast(), v.len(), 8, |a, b| (*a.cast::<u32>()).cmp(&*b.cast::<u32>())) };
        assert_eq!(v, want);
        // Answers that make no sense end all the same.
        // SAFETY: as above.
        unsafe { sort(v.as_mut_ptr().cast(), v.len(), 8, |_, _| Ordering::Greater) };
        assert_eq!(v.iter().map(|x| x.1 as u64).sum::<u64>(), 999 * 500);
    }
}
