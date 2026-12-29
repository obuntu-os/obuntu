//! `setiopolicy_np`: how much a program or one of its threads cares for how fast its files are read
//! and written, which is Linux's priority for that; and how it wants files to behave.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{c_int, c_long};
use std::sync::Mutex;

const DISK: c_int = 0;
/// Its access times, files that are not here yet, and the like.
const LAST_TYPE: c_int = 10;
const PROCESS: c_int = 0;
const THREAD: c_int = 1;
const BACKGROUND: c_int = 2;
const PASSIVE: c_int = 2;
const THROTTLE: c_int = 3;
const UTILITY: c_int = 4;
const STANDARD: c_int = 5;
const INVALID: c_int = 22;

type Policies = HashMap<(c_int, c_int), c_int>;
static OF_PROCESS: Mutex<Option<Policies>> = Mutex::new(None);
thread_local! { static OF_THREAD: RefCell<Policies> = RefCell::default(); }

/// Linux's class and level: best effort counts from 0 (first) to 7, and idle comes last of all.
fn priority(policy: c_int) -> c_int {
    const BEST_EFFORT: c_int = 2 << 13;
    const IDLE: c_int = 3 << 13;
    match policy {
        THROTTLE => IDLE,
        PASSIVE => BEST_EFFORT | 7,
        UTILITY => BEST_EFFORT | 6,
        STANDARD => BEST_EFFORT | 5,
        // What nothing was asked for has: it follows from how nice the program is.
        _ => 0,
    }
}
fn apply(thread: c_int, policy: c_int) -> bool {
    unsafe extern "C" {
        fn syscall(n: c_long, ...) -> c_long;
    }
    const IOPRIO_SET: c_long = if cfg!(target_arch = "x86_64") { 251 } else { 30 };
    const ONE: c_int = 1;
    unsafe { syscall(IOPRIO_SET, ONE, thread, priority(policy)) == 0 }
}
fn fail(why: c_int) -> c_int {
    unsafe { *crate::darwin_error() = why };
    -1
}

extern "C" fn setiopolicy(kind: c_int, scope: c_int, policy: c_int) -> c_int {
    if !(DISK..=LAST_TYPE).contains(&kind) || !(PROCESS..=BACKGROUND).contains(&scope) || policy < 0 || kind == DISK && policy > STANDARD {
        return fail(INVALID);
    }
    if kind == DISK && scope != BACKGROUND {
        let done = if scope == THREAD {
            apply(0, policy)
        } else {
            let all = std::fs::read_dir("/proc/self/task").into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok());
            // A thread that ends meanwhile needs none.
            all.fold(false, |any, t| apply(t, policy) || any)
        };
        if !done {
            return fail(INVALID);
        }
    }
    if scope == THREAD {
        OF_THREAD.with_borrow_mut(|t| t.insert((kind, scope), policy));
    } else {
        OF_PROCESS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert((kind, scope), policy);
    }
    0
}
extern "C" fn getiopolicy(kind: c_int, scope: c_int) -> c_int {
    if !(DISK..=LAST_TYPE).contains(&kind) || !(PROCESS..=BACKGROUND).contains(&scope) {
        return fail(INVALID);
    }
    let of_process = |scope| OF_PROCESS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|p| p.get(&(kind, scope)).copied());
    match scope {
        THREAD => OF_THREAD.with_borrow(|t| t.get(&(kind, scope)).copied()).or_else(|| of_process(PROCESS)),
        _ => of_process(scope),
    }
    .unwrap_or(0)
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    syms.insert("_setiopolicy_np", setiopolicy as *const () as usize);
    syms.insert("_getiopolicy_np", getiopolicy as *const () as usize);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_that_does_not_mind_waits_for_the_others() {
        unsafe extern "C" {
            fn syscall(n: c_long, ...) -> c_long;
        }
        const IOPRIO_GET: c_long = if cfg!(target_arch = "x86_64") { 252 } else { 31 };
        std::thread::spawn(|| {
            assert_eq!(getiopolicy(DISK, THREAD), 0);
            assert_eq!(setiopolicy(DISK, THREAD, THROTTLE), 0);
            assert_eq!(getiopolicy(DISK, THREAD), THROTTLE);
            assert_eq!(unsafe { syscall(IOPRIO_GET, 1 as c_int, 0 as c_int) } >> 13, 3);
            assert_eq!(setiopolicy(DISK, THREAD, 77), -1);
        })
        .join()
        .unwrap();
        assert_eq!(getiopolicy(DISK, THREAD), 0, "another thread has its own");
    }
}
