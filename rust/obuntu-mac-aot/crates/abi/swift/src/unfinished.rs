//! Types that are being laid out. One thread does that for a type, and the others wait for it.
//! Two types can need each other, though: what is not there yet is told so
//! (`MetadataState::Abstract`), the one that needs it is put off, and whoever finishes the
//! first finishes the second after it. Nobody takes a type for smaller than it is.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::thread::ThreadId;

/// It is there, and nothing is known of its layout.
pub const ABSTRACT: usize = 0xff;

/// What came of laying out a type.
pub enum Step {
    Done,
    /// That it needs this one first.
    Needs(usize),
}
type Work = Box<dyn FnMut() -> Step + Send>;

struct Progress {
    owner: ThreadId,
    put_off: bool,
}
#[derive(Default)]
struct All {
    types: HashMap<usize, Progress>,
    /// The thread that each one waits for.
    waiting: HashMap<ThreadId, ThreadId>,
    /// What is done after a type: by that type.
    after: HashMap<usize, Vec<(usize, Work)>>,
}
static ALL: Mutex<Option<All>> = Mutex::new(None);
static NEWS: Condvar = Condvar::new();
thread_local! {
    /// How many types this thread is in the middle of.
    static DEPTH: Cell<usize> = const { Cell::new(0) };
}

fn me() -> ThreadId {
    std::thread::current().id()
}
fn lock() -> MutexGuard<'static, Option<All>> {
    let mut g = ALL.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(All::default);
    g
}
impl All {
    /// Whether `owner` waits, over however many others, for this thread.
    fn waits_for_us(&self, owner: ThreadId) -> bool {
        let (us, mut at) = (me(), owner);
        while let Some(&next) = self.waiting.get(&at) {
            if next == us {
                return true;
            }
            at = next;
        }
        false
    }
}

pub fn is_unfinished(meta: usize) -> bool {
    lock().as_ref().is_some_and(|a| a.types.contains_key(&meta))
}
/// Takes on a type; false if another did.
pub fn claim(meta: usize) -> bool {
    let mut g = lock();
    let all = g.as_mut().unwrap();
    if all.types.contains_key(&meta) {
        return false;
    }
    all.types.insert(meta, Progress { owner: me(), put_off: false });
    true
}
/// Gives up one that was taken on and that nobody else knows of.
pub fn give_up(meta: usize) {
    lock().as_mut().unwrap().types.remove(&meta);
    NEWS.notify_all();
}
/// How far a type is: 0 when it is finished, which is waited for. Only who is in the middle of
/// another type gets [`ABSTRACT`], where waiting would be for itself.
pub fn state(meta: usize) -> usize {
    let mut g = lock();
    loop {
        let all = g.as_mut().unwrap();
        let Some(p) = all.types.get(&meta) else { return 0 };
        let (owner, put_off) = (p.owner, p.put_off);
        let inside = DEPTH.with(Cell::get) > 0;
        if owner == me() || inside && (put_off || all.waits_for_us(owner)) {
            return ABSTRACT;
        }
        all.waiting.insert(me(), owner);
        g = NEWS.wait(g).unwrap_or_else(|e| e.into_inner());
        g.as_mut().unwrap().waiting.remove(&me());
    }
}
/// Does the work of a type that this thread took on; says how far the type is after it.
pub fn finish(meta: usize, mut work: Work) -> usize {
    // What needs a type that is there by now tries again; not for ever, if it makes that up.
    const TRIES: usize = 4;
    let mut tries = 0;
    loop {
        DEPTH.with(|d| d.set(d.get() + 1));
        let step = work();
        DEPTH.with(|d| d.set(d.get() - 1));
        let Step::Needs(other) = step else { break };
        let mut g = lock();
        let all = g.as_mut().unwrap();
        let Some(owner) = all.types.get(&other).map(|p| p.owner).filter(|_| other != meta) else {
            tries += 1;
            if tries < TRIES {
                continue;
            }
            break;
        };
        // Whoever finishes that one goes on with this.
        all.types.insert(meta, Progress { owner, put_off: true });
        all.after.entry(other).or_default().push((meta, work));
        drop(g);
        NEWS.notify_all();
        return state(meta);
    }
    let next = {
        let mut g = lock();
        let all = g.as_mut().unwrap();
        all.types.remove(&meta);
        let next = all.after.remove(&meta).unwrap_or_default();
        for (m, _) in &next {
            all.types.insert(*m, Progress { owner: me(), put_off: false });
        }
        next
    };
    NEWS.notify_all();
    for (m, w) in next {
        finish(m, w);
    }
    0
}
/// For a type made of others, of which one was unfinished when it was made: makes it again when
/// they are all there. It was taken on before anybody could know of it.
pub fn follow(meta: usize, parts: Vec<usize>, mut again: impl FnMut(usize) + Send + 'static) {
    finish(meta, Box::new(move || match parts.iter().find(|p| is_unfinished(**p)) {
        Some(p) => Step::Needs(*p),
        None => {
            again(meta);
            Step::Done
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::sync::{Arc, Barrier};

    /// A needs the size of B, and B only that A is there: from both sides at once.
    #[test]
    fn two_types_that_need_each_other_are_both_finished() {
        for round in 0..200usize {
            let (a, b) = (0x1000 + round * 32, 0x1010 + round * 32);
            let sizes = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
            let start = Arc::new(Barrier::new(2));
            fn get(meta: usize, a: usize, b: usize, sizes: &Arc<[AtomicUsize; 2]>) -> usize {
                if !claim(meta) {
                    return state(meta);
                }
                if sizes[(meta == b) as usize].load(SeqCst) != 0 {
                    give_up(meta);
                    return 0;
                }
                let s = sizes.clone();
                finish(meta, Box::new(move || {
                    if meta == a {
                        if get(b, a, b, &s) != 0 {
                            return Step::Needs(b);
                        }
                        s[0].store(s[1].load(SeqCst) + 1, SeqCst);
                    } else {
                        get(a, a, b, &s);
                        s[1].store(100, SeqCst);
                    }
                    Step::Done
                }))
            }
            let seen: Vec<(usize, usize)> = std::thread::scope(|t| {
                let all: Vec<_> = [a, b].map(|m| {
                    let (sizes, start) = (sizes.clone(), start.clone());
                    t.spawn(move || {
                        start.wait();
                        let state = get(m, a, b, &sizes);
                        (state, sizes[(m == b) as usize].load(SeqCst))
                    })
                }).into();
                all.into_iter().map(|t| t.join().unwrap()).collect()
            });
            assert_eq!(seen, [(0, 101), (0, 100)], "round {round}");
            assert!(!is_unfinished(a) && !is_unfinished(b));
        }
    }
}
