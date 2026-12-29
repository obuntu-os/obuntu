//! What dictionaries and sets keep their contents in: in the order it was put there, with an
//! index by hash once there is more than a little of it.

use crate::payload::objc_objects_equal;
use obuntu_abi_objc::runtime::objc_msgSend;
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard};

/// Something that is found by one object: itself, or its key.
pub trait Item: Copy + PartialEq {
    fn key(&self) -> usize;
}
impl Item for usize {
    fn key(&self) -> usize {
        *self
    }
}
impl Item for (usize, usize) {
    fn key(&self) -> usize {
        self.0
    }
}
#[derive(Default)]
struct Index {
    places: HashMap<u64, Vec<u32>>,
    hashes: Vec<u64>,
}
/// A list that forgets its index when it is changed other than through the functions here.
pub struct Entries<T> {
    all: Vec<T>,
    index: Option<Box<Index>>,
}
impl<T> Default for Entries<T> {
    fn default() -> Self {
        Entries { all: Vec::new(), index: None }
    }
}
impl<T> From<Vec<T>> for Entries<T> {
    fn from(all: Vec<T>) -> Self {
        Entries { all, index: None }
    }
}
impl<T> IntoIterator for Entries<T> {
    type Item = T;
    type IntoIter = std::vec::IntoIter<T>;
    fn into_iter(self) -> std::vec::IntoIter<T> {
        self.all.into_iter()
    }
}
impl<T> std::ops::Deref for Entries<T> {
    type Target = Vec<T>;
    fn deref(&self) -> &Vec<T> {
        &self.all
    }
}
impl<T> std::ops::DerefMut for Entries<T> {
    fn deref_mut(&mut self) -> &mut Vec<T> {
        self.index = None;
        &mut self.all
    }
}

fn lock<T>(m: &Mutex<Entries<T>>) -> MutexGuard<'_, Entries<T>> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
fn hash_of(o: usize) -> u64 {
    objc_msgSend(o as *mut c_void, intern_sel("hash"), 0, 0, 0, 0) as u64
}
fn equal(a: usize, b: usize) -> bool {
    objc_objects_equal(a as *mut c_void, b as *mut c_void)
}
const FEW: usize = 8;

/// Where something is, and what. Objects are asked about each other with nothing locked, as
/// their answers may be an app's code.
pub fn find<T: Item>(m: &Mutex<Entries<T>>, key: *const c_void) -> Option<(usize, T)> {
    let key = key as usize;
    let some = {
        let g = lock(m);
        (g.all.len() <= FEW).then(|| g.all.clone())
    };
    if let Some(all) = some {
        return all.into_iter().enumerate().find(|(_, x)| equal(x.key(), key));
    }
    if key == 0 {
        return None;
    }
    let h = hash_of(key);
    let mut g = lock(m);
    if g.index.is_none() {
        let all = g.all.clone();
        drop(g);
        let hashes: Vec<u64> = all.iter().map(|x| hash_of(x.key())).collect();
        g = lock(m);
        if g.index.is_none() {
            if g.all != all {
                // Someone changes it at the same time: this once it is searched from the start.
                let all = g.all.clone();
                drop(g);
                return all.into_iter().enumerate().find(|(_, x)| equal(x.key(), key));
            }
            let mut places: HashMap<u64, Vec<u32>> = HashMap::with_capacity(hashes.len());
            for (i, h) in hashes.iter().enumerate() {
                places.entry(*h).or_default().push(i as u32);
            }
            g.index = Some(Box::new(Index { places, hashes }));
        }
    }
    let some: Vec<(usize, T)> = g.index.as_ref().and_then(|x| x.places.get(&h)).map(|p| p.iter().map(|&i| (i as usize, g.all[i as usize])).collect()).unwrap_or_default();
    drop(g);
    some.into_iter().find(|(_, x)| equal(x.key(), key))
}
/// Puts something at the end. It is not there yet.
pub fn push<T: Item>(m: &Mutex<Entries<T>>, new: T) {
    let h = if lock(m).index.is_some() { hash_of(new.key()) } else { 0 };
    let mut g = lock(m);
    let g = &mut *g;
    g.all.push(new);
    // It may have got one in between.
    match &mut g.index {
        Some(x) if h != 0 || x.hashes.len() + 1 == g.all.len() => {
            x.places.entry(h).or_default().push(g.all.len() as u32 - 1);
            x.hashes.push(h);
        }
        _ => g.index = None,
    }
}
/// Puts another in the place of what was found there, if it still is. Both have equal keys.
pub fn replace<T: Item>(m: &Mutex<Entries<T>>, at: usize, was: T, new: T) -> bool {
    let mut g = lock(m);
    let there = g.all.get(at) == Some(&was);
    if there {
        g.all[at] = new;
    }
    there
}
/// Takes out what was found, if it is still there.
pub fn remove<T: Item>(m: &Mutex<Entries<T>>, at: usize, was: T) -> bool {
    let mut g = lock(m);
    let g = &mut *g;
    if g.all.get(at) != Some(&was) {
        return false;
    }
    let Some(x) = &mut g.index else {
        g.all.remove(at);
        return true;
    };
    // The last one takes its place, so that no other moves.
    let last = g.all.len() - 1;
    g.all.swap_remove(at);
    let h = x.hashes.swap_remove(at);
    if let Some(p) = x.places.get_mut(&h) {
        p.retain(|&i| i as usize != at);
        if p.is_empty() {
            x.places.remove(&h);
        }
    }
    if last != at {
        if let Some(i) = x.places.get_mut(&x.hashes[at]).and_then(|p| p.iter_mut().find(|i| **i as usize == last)) {
            *i = at as u32;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use crate::support::*;

    #[test]
    fn many_are_found_changed_and_taken_out() {
        crate::init_foundation_classes();
        let d = send(class("NSMutableDictionary"), "dictionary", &[]);
        let s = send(class("NSMutableSet"), "set", &[]);
        let n = 20_000usize;
        let number = |n: usize| send(class("NSNumber"), "numberWithInteger:", &[n]);
        pooled(|| {
            for i in 0..n {
                send(d, "setObject:forKey:", &[number(i) as usize, text(&format!("key {i}")) as usize]);
                send(s, "addObject:", &[text(&format!("key {}", i % 5000)) as usize]);
            }
            for i in (0..n).step_by(3) {
                send(d, "removeObjectForKey:", &[text(&format!("key {i}")) as usize]);
            }
            for i in (1..n).step_by(3) {
                send(d, "setObject:forKey:", &[number(i * 2) as usize, text(&format!("key {i}")) as usize]);
            }
        });
        assert_eq!(send(d, "count", &[]) as usize, n - n.div_ceil(3));
        assert_eq!(send(s, "count", &[]) as usize, 5000);
        for i in 0..n {
            pooled(|| {
                let v = send(d, "objectForKey:", &[text(&format!("key {i}")) as usize]);
                match i % 3 {
                    0 => assert!(v.is_null(), "{i}"),
                    r => assert_eq!(send(v, "integerValue", &[]) as usize, if r == 1 { i * 2 } else { i }),
                }
            });
        }
        let copy = objc_autorelease(send(d, "copy", &[]));
        assert!(asks(copy, "isEqualToDictionary:", &[d as usize]));
    }
}
