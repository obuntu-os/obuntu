//! What Mach does to threads: holding them, looking at them, and what is asked of the scheduler.
//!
//! What a thread or a program is wanted for (`thread_policy_set`, `task_policy_set`) is kept and
//! told, and changes nothing: Linux lets programs only give priority up, never take it back.
//! Not provided: the registers of a translated program, and of vectors.

use crate::mach_ipc::thread_of_port;
use crate::xnu_syscall::{sigaction, LinuxSigaction};
use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Mutex, MutexGuard, Once, OnceLock};
use std::time::{Duration, Instant};

const DONE: c_int = 0;
const INVALID_ARGUMENT: c_int = 4;
const FAILURE: c_int = 5;
const TERMINATED: c_int = 37;

extern "C" {
    fn syscall(n: i64, ...) -> i64;
    fn getpid() -> i32;
    fn gettid() -> i32;
    fn __libc_current_sigrtmin() -> c_int;
    fn __errno_location() -> *mut c_int;
}
const REGISTERS: usize = 18;
/// One thread that is held or looked at. The thread itself reads these while it is stopped
/// anywhere, so there are no locks and no memory is asked for.
struct Slot {
    thread: AtomicU32,
    /// Counts what it was asked, and the last of these it looked after.
    asked: AtomicU32,
    /// How often it is held.
    holds: AtomicU32,
    stopped: AtomicU32,
    ends: AtomicBool,
    /// Where the system has its registers while it is held.
    at: AtomicUsize,
    registers: [AtomicU64; REGISTERS],
}
const MOST: usize = 1024;
static SLOTS: [Slot; MOST] = [const {
    Slot { thread: AtomicU32::new(0), asked: AtomicU32::new(0), holds: AtomicU32::new(0), stopped: AtomicU32::new(0), ends: AtomicBool::new(false), at: AtomicUsize::new(0), registers: [const { AtomicU64::new(0) }; REGISTERS] }
}; MOST];
/// Only one is held, looked at or let go at a time.
fn turn() -> MutexGuard<'static, ()> {
    static T: Mutex<()> = Mutex::new(());
    T.lock().unwrap_or_else(|e| e.into_inner())
}
fn futex_wait(at: &AtomicU32, was: u32, most: Option<Duration>) {
    let t = most.map(|d| [d.as_secs() as i64, d.subsec_nanos() as i64]);
    unsafe { syscall(202, at.as_ptr(), 128, was, t.as_ref().map_or(std::ptr::null(), |t| t.as_ptr())) };
}
fn futex_wake(at: &AtomicU32) {
    unsafe { syscall(202, at.as_ptr(), 129, i32::MAX) };
}
extern "C" fn stopped(_sig: c_int, _info: *mut c_void, context: *mut c_void) {
    let me = unsafe { gettid() } as u32;
    let Some(s) = SLOTS.iter().find(|s| s.thread.load(SeqCst) == me) else { return };
    let errno = unsafe { *__errno_location() };
    const REGISTERS_AT: usize = 40;
    let at = context as usize + REGISTERS_AT;
    for (i, r) in s.registers.iter().enumerate() {
        r.store(unsafe { *(at as *const u64).add(i) }, SeqCst);
    }
    s.at.store(at, SeqCst);
    loop {
        if s.ends.load(SeqCst) {
            // As Mach ends one: at once, whatever it has.
            s.thread.store(0, SeqCst);
            const EXIT: i64 = 60;
            unsafe { syscall(EXIT, 0) };
        }
        // In this order: what is said to be looked after was seen.
        let asked = s.asked.load(SeqCst);
        let holds = s.holds.load(SeqCst);
        s.stopped.store(asked, SeqCst);
        futex_wake(&s.stopped);
        if holds == 0 {
            break;
        }
        futex_wait(&s.holds, holds, None);
    }
    s.at.store(0, SeqCst);
    unsafe { *__errno_location() = errno };
}
fn signal() -> c_int {
    static SET: Once = Once::new();
    // One that no Mac program knows of; the lowest are the system's own.
    let sig = unsafe { __libc_current_sigrtmin() } + 9;
    SET.call_once(|| {
        const WITH_CONTEXT: c_int = 4;
        const RESTART: c_int = 0x1000_0000;
        let a = LinuxSigaction { sa_handler: stopped as *const () as usize, sa_mask: [!0; 16], sa_flags: WITH_CONTEXT | RESTART, _pad: 0, sa_restorer: 0 };
        unsafe { sigaction(sig, &a, std::ptr::null_mut()) };
    });
    sig
}
fn is_there(thread: u32) -> bool {
    // Asks for no memory: the thread that hands it out may be held.
    const TGKILL: i64 = 234;
    thread != 0 && unsafe { syscall(TGKILL, getpid(), thread, 0) } == 0
}
fn slot(thread: u32) -> Option<&'static Slot> {
    if let Some(s) = SLOTS.iter().find(|s| s.thread.load(SeqCst) == thread) {
        return Some(s);
    }
    let free = SLOTS.iter().find(|s| {
        let t = s.thread.load(SeqCst);
        t == 0 || !is_there(t)
    })?;
    free.holds.store(0, SeqCst);
    free.ends.store(false, SeqCst);
    free.at.store(0, SeqCst);
    free.thread.store(thread, SeqCst);
    Some(free)
}
/// Has a thread look after what is asked of it, and waits until it did.
fn poke(s: &Slot, thread: u32) -> c_int {
    const TGKILL: i64 = 234;
    let asked = s.asked.fetch_add(1, SeqCst).wrapping_add(1);
    if unsafe { syscall(TGKILL, getpid(), thread, signal()) } != 0 {
        return TERMINATED;
    }
    let started = Instant::now();
    loop {
        let seen = s.stopped.load(SeqCst);
        if seen == asked {
            break;
        }
        futex_wait(&s.stopped, seen, Some(Duration::from_millis(50)));
        if !is_there(thread) {
            return TERMINATED;
        }
        // One that the system itself holds up cannot be stopped by a program.
        if started.elapsed() > Duration::from_secs(5) {
            return FAILURE;
        }
    }
    DONE
}
/// One that is held already, which is there.
fn held(port: u32) -> Option<(u32, &'static Slot)> {
    let t = thread_of_port(port)?;
    let s = SLOTS.iter().find(|s| s.thread.load(SeqCst) == t && s.holds.load(SeqCst) > 0)?;
    Some((t, s))
}
fn known(port: u32) -> Option<(u32, &'static Slot)> {
    let t = thread_of_port(port).filter(|t| is_there(*t))?;
    Some((t, slot(t)?))
}
fn me() -> u32 {
    unsafe { gettid() as u32 }
}
extern "C" fn suspend(port: u32) -> c_int {
    let own = turn();
    let Some((t, s)) = known(port) else { return INVALID_ARGUMENT };
    if s.holds.fetch_add(1, SeqCst) > 0 {
        return DONE;
    }
    if t == me() {
        // It stops here itself, so others have their turn.
        drop(own);
        return poke(s, t);
    }
    let r = poke(s, t);
    if r != DONE {
        s.holds.store(0, SeqCst);
        futex_wake(&s.holds);
    }
    r
}
extern "C" fn resume(port: u32) -> c_int {
    let _own = turn();
    let Some((_, s)) = held(port).or_else(|| known(port)) else { return INVALID_ARGUMENT };
    // One that is not held cannot be let go.
    if s.holds.try_update(SeqCst, SeqCst, |n| n.checked_sub(1)).is_err() {
        return FAILURE;
    }
    futex_wake(&s.holds);
    DONE
}
extern "C" fn terminate(port: u32) -> c_int {
    let own = turn();
    let Some((t, s)) = known(port) else { return INVALID_ARGUMENT };
    s.ends.store(true, SeqCst);
    if s.holds.swap(0, SeqCst) > 0 {
        futex_wake(&s.holds);
        return DONE;
    }
    if t == me() {
        drop(own);
    }
    match poke(s, t) {
        TERMINATED => DONE,
        r => r,
    }
}

/// Where each of Darwin's 21 is in Linux's; the last three are of segments.
const ORDER: [usize; 18] = [13, 11, 14, 12, 8, 9, 10, 15, 0, 1, 2, 3, 4, 5, 6, 7, 16, 17];
const STATE: c_int = 7;
const STATE64: c_int = 4;
const WORDS64: u32 = 42;
/// What comes before the registers where the app does not say which kind it means.
const HEAD: u32 = 2;
const CODE_SEGMENT: u64 = 0x2b;
extern "C" fn get_state(port: u32, flavor: c_int, out: *mut u32, count: *mut u32) -> c_int {
    let head = match flavor {
        STATE64 => 0,
        STATE => HEAD,
        _ => return INVALID_ARGUMENT,
    };
    if out.is_null() || count.is_null() || unsafe { *count } < WORDS64 + head {
        return INVALID_ARGUMENT;
    }
    let _own = turn();
    let Some((t, s)) = held(port).or_else(|| known(port)) else { return INVALID_ARGUMENT };
    if s.holds.load(SeqCst) == 0 {
        let r = poke(s, t);
        if r != DONE {
            return r;
        }
    }
    let mut all = [0u64; 21];
    for (to, from) in all.iter_mut().zip(ORDER) {
        *to = s.registers[from].load(SeqCst);
    }
    all[18] = CODE_SEGMENT;
    unsafe {
        if head > 0 {
            (*out, *out.add(1)) = (STATE64 as u32, WORDS64);
        }
        std::ptr::copy_nonoverlapping(all.as_ptr() as *const u32, out.add(head as usize), WORDS64 as usize);
        *count = WORDS64 + head;
    }
    DONE
}
extern "C" fn set_state(port: u32, flavor: c_int, state: *const u32, count: u32) -> c_int {
    let head = match flavor {
        STATE64 => 0,
        STATE => HEAD,
        _ => return INVALID_ARGUMENT,
    };
    if state.is_null() || count < WORDS64 + head {
        return INVALID_ARGUMENT;
    }
    let _own = turn();
    let Some((_, s)) = known(port) else { return INVALID_ARGUMENT };
    let at = s.at.load(SeqCst);
    // One that runs has them in use.
    if s.holds.load(SeqCst) == 0 || at == 0 {
        return FAILURE;
    }
    const FLAGS: usize = 17;
    /// The flags that a program may set.
    const PROGRAMS: u64 = 0xcd5;
    for (i, to) in ORDER.into_iter().enumerate() {
        let v = unsafe { (state.add(head as usize) as *const u64).add(i).read_unaligned() };
        let v = if to == FLAGS { s.registers[FLAGS].load(SeqCst) & !PROGRAMS | v & PROGRAMS } else { v };
        s.registers[to].store(v, SeqCst);
        unsafe { *(at as *mut u64).add(to) = v };
    }
    DONE
}

/// What one frame of a stack says: where it goes back to, and the frame before it.
extern "C" fn decode_frame(frame: usize, back_to: *mut usize) -> usize {
    if frame == 0 || frame % 8 != 0 {
        return 0;
    }
    let at = frame as *const usize;
    unsafe {
        if !back_to.is_null() {
            *back_to = *at.add(1);
        }
        *at
    }
}

// ---------------------------------------------------------------- What they are wanted for

type Wanted = HashMap<(u32, u32), Vec<i32>>;
fn wanted() -> MutexGuard<'static, Wanted> {
    static W: OnceLock<Mutex<Wanted>> = OnceLock::new();
    W.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}
extern "C" fn policy_set(of: u32, flavor: u32, info: *const i32, count: u32) -> c_int {
    const MOST: u32 = 64;
    if info.is_null() || count == 0 || count > MOST {
        return INVALID_ARGUMENT;
    }
    let all = unsafe { std::slice::from_raw_parts(info, count as usize) }.to_vec();
    let mut w = wanted();
    // Threads that are gone want nothing.
    w.retain(|k, _| thread_of_port(k.0).is_none_or(is_there));
    w.insert((of, flavor), all);
    DONE
}
extern "C" fn policy_get(of: u32, flavor: u32, info: *mut i32, count: *mut u32, usual: *mut i32) -> c_int {
    if info.is_null() || count.is_null() {
        return INVALID_ARGUMENT;
    }
    let asks_usual = !usual.is_null() && unsafe { *usual } != 0;
    let set = (!asks_usual).then(|| wanted().get(&(of, flavor)).cloned()).flatten();
    const EXTENDED: u32 = 1;
    const IN_TIME: u32 = 2;
    let is_thread = thread_of_port(of).is_some();
    // Only of what a thread has to be done with in time is it said that nobody asked for it.
    let says_usual = asks_usual || is_thread && flavor == IN_TIME && set.is_none();
    // Shared out by time, and nothing else of note.
    let all = set.unwrap_or_else(|| match flavor {
        EXTENDED if is_thread => vec![1],
        IN_TIME if is_thread => vec![0, 0, 0, 1],
        _ => vec![0],
    });
    let room = unsafe { *count } as usize;
    for i in 0..room {
        unsafe { *info.add(i) = all.get(i).copied().unwrap_or(0) };
    }
    unsafe {
        *count = room.min(all.len()) as u32;
        if !usual.is_null() {
            *usual = says_usual as i32;
        }
    }
    DONE
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let functions: &[(&'static str, *const ())] = &[
        ("_thread_suspend", suspend as *const ()),
        ("_thread_resume", resume as *const ()),
        ("_thread_terminate", terminate as *const ()),
        ("_thread_get_state", get_state as *const ()),
        ("_thread_set_state", set_state as *const ()),
        ("_pthread_stack_frame_decode_np", decode_frame as *const ()),
        ("_thread_policy_set", policy_set as *const ()),
        ("_thread_policy_get", policy_get as *const ()),
        ("_task_policy_set", policy_set as *const ()),
        ("_task_policy_get", policy_get as *const ()),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mach_ipc::{mach_thread_self, thread_port};
    use std::sync::Arc;

    fn counts() -> (Arc<AtomicU64>, Arc<AtomicBool>, u32) {
        let (n, stop) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)));
        let (t, r) = std::sync::mpsc::channel();
        let (m, s) = (n.clone(), stop.clone());
        std::thread::spawn(move || {
            t.send(mach_thread_self()).unwrap();
            while !s.load(SeqCst) {
                m.fetch_add(1, SeqCst);
            }
        });
        (n, stop, r.recv().unwrap())
    }
    #[test]
    fn a_thread_that_is_held_stands_still_until_it_is_let_go() {
        let (n, stop, port) = counts();
        for _ in 0..200 {
            assert_eq!((suspend(port), suspend(port)), (DONE, DONE));
            let was = n.load(SeqCst);
            std::thread::sleep(Duration::from_micros(200));
            assert_eq!((n.load(SeqCst), resume(port)), (was, DONE));
            assert_eq!(n.load(SeqCst), was);
            assert_eq!(resume(port), DONE);
            let t = Instant::now();
            while n.load(SeqCst) == was {
                assert!(t.elapsed() < Duration::from_secs(5), "it goes on");
            }
        }
        assert_eq!(resume(port), FAILURE);
        let mut all = [0u32; 44];
        let mut count = 44;
        assert_eq!((suspend(port), get_state(port, STATE, all.as_mut_ptr(), &mut count)), (DONE, DONE));
        let sp = all[2 + 14] as u64 | (all[2 + 15] as u64) << 32;
        let near = std::fs::read_to_string("/proc/self/maps").unwrap().lines().any(|l| {
            let (a, b) = l.split(' ').next().unwrap().split_once('-').unwrap();
            let x = |s| u64::from_str_radix(s, 16).unwrap();
            (x(a)..x(b)).contains(&sp)
        });
        assert!(near && count == 44 && all[0] == STATE64 as u32);
        assert_eq!((set_state(port, STATE, all.as_ptr(), 44), resume(port), set_state(port, STATE, all.as_ptr(), 44)), (DONE, DONE, FAILURE));
        stop.store(true, SeqCst);
    }
    #[test]
    fn a_thread_is_ended_and_what_is_wanted_is_kept() {
        let (n, _stop, port) = counts();
        assert_eq!(terminate(port), DONE);
        let t = Instant::now();
        while is_there(thread_of_port(port).unwrap()) {
            assert!(t.elapsed() < Duration::from_secs(5));
        }
        let was = n.load(SeqCst);
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!((n.load(SeqCst), suspend(port), suspend(thread_port(1))), (was, INVALID_ARGUMENT, INVALID_ARGUMENT));
        let me = mach_thread_self();
        let (mut v, mut count, mut usual) = ([9i32; 2], 2u32, 0i32);
        assert_eq!((policy_get(me, 3, v.as_mut_ptr(), &mut count, &mut usual), usual, v[0]), (DONE, 0, 0));
        // A program that asks what it is wanted for is not told that this is the usual.
        const PROGRAM: u32 = 1;
        assert_eq!((policy_get(PROGRAM, 1, v.as_mut_ptr(), &mut count, &mut usual), usual, v[0]), (DONE, 0, 0));
        let (mut time, mut four) = ([9i32; 4], 4u32);
        assert_eq!((policy_get(me, 2, time.as_mut_ptr(), &mut four, &mut usual), usual, time), (DONE, 1, [0, 0, 0, 1]));
        assert_eq!(policy_set(me, 3, [5].as_ptr(), 1), DONE);
        (count, usual) = (2, 0);
        assert_eq!((policy_get(me, 3, v.as_mut_ptr(), &mut count, &mut usual), v[0], count, usual), (DONE, 5, 1, 0));
        let (mut all, mut count) = ([0u32; 42], 42);
        assert_eq!(get_state(me, STATE64, all.as_mut_ptr(), &mut count), DONE);
        assert!(all[14] != 0);
        let (frame, mut back) = ([7usize, 9], 0);
        assert_eq!((decode_frame(frame.as_ptr() as usize, &mut back), back, decode_frame(0, &mut back)), (7, 9, 0));
    }
}
