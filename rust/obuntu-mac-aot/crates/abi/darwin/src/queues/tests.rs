use super::*;
use crate::sync::*;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

const CONCURRENT: *const c_void = 1 as *const c_void;

/// Has a queue do a closure.
fn later(q: *mut c_void, f: impl FnOnce() + Send + 'static) {
    submit(q, f, dispatch_async_f);
}
fn submit(q: *mut c_void, f: impl FnOnce() + Send + 'static, how: extern "C" fn(*mut c_void, *mut c_void, Function)) {
    extern "C" fn go(f: *mut c_void) {
        let f = unsafe { Box::from_raw(f as *mut Box<dyn FnOnce() + Send>) };
        f();
    }
    let f: Box<dyn FnOnce() + Send> = Box::new(f);
    how(q, Box::into_raw(Box::new(f)) as *mut c_void, go);
}
fn wait_for(what: &str, f: impl Fn() -> bool) {
    let from = Instant::now();
    while !f() {
        assert!(from.elapsed() < Duration::from_secs(10), "still waits for {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}
fn serial(target: *mut c_void) -> *mut c_void {
    dispatch_queue_create_with_target(c"test".as_ptr(), std::ptr::null(), target)
}

/// Counts how many are in it at once.
#[derive(Default)]
struct Room {
    now: AtomicUsize,
    most: AtomicUsize,
    all: AtomicUsize,
}
impl Room {
    fn visit(&self) {
        let n = self.now.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(n, Ordering::SeqCst);
        std::thread::sleep(Duration::from_micros(200));
        self.now.fetch_sub(1, Ordering::SeqCst);
        self.all.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn queues_that_target_a_serial_one_take_turns() {
    let base = serial(std::ptr::null_mut());
    let queues = [serial(base), serial(base), base, dispatch_queue_create_with_target(c"wide".as_ptr(), CONCURRENT, base)].map(|q| q as usize);
    let room = Arc::new(Room::default());
    for i in 0..200 {
        let r = room.clone();
        later(queues[i % 4] as *mut c_void, move || r.visit());
    }
    // Others that wait for their turn, from threads of their own.
    std::thread::scope(|s| {
        for q in queues {
            let r = room.clone();
            s.spawn(move || {
                for _ in 0..20 {
                    let r = r.clone();
                    submit(q as *mut c_void, move || r.visit(), dispatch_sync_f);
                }
            });
        }
    });
    wait_for("all of them", || room.all.load(Ordering::SeqCst) == 280);
    assert_eq!(room.most.load(Ordering::SeqCst), 1);
}

#[test]
fn a_serial_queue_keeps_the_order_whoever_waits() {
    let q = serial(std::ptr::null_mut());
    let seen = Arc::new(Mutex::new(Vec::new()));
    for i in 0..300 {
        let s = seen.clone();
        let note = move || s.lock().unwrap().push(i);
        if i % 7 == 0 { submit(q, note, dispatch_sync_f) } else { later(q, note) }
    }
    submit(q, || {}, dispatch_sync_f);
    assert_eq!(*seen.lock().unwrap(), (0..300).collect::<Vec<_>>());
}

#[test]
fn barriers_are_alone_and_the_others_are_not() {
    let q = dispatch_queue_create(c"wide".as_ptr(), CONCURRENT);
    let (readers, writers, wrong) = (Arc::new(Room::default()), Arc::new(Room::default()), Arc::new(AtomicBool::new(false)));
    for i in 0..120 {
        let (r, w, bad) = (readers.clone(), writers.clone(), wrong.clone());
        let check = move || {
            if i % 10 == 5 {
                bad.fetch_or(r.now.load(Ordering::SeqCst) != 0, Ordering::SeqCst);
                w.visit();
                bad.fetch_or(r.now.load(Ordering::SeqCst) != 0, Ordering::SeqCst);
            } else {
                bad.fetch_or(w.now.load(Ordering::SeqCst) != 0, Ordering::SeqCst);
                r.visit();
            }
        };
        submit(q, check, if i % 10 == 5 { dispatch_barrier_async_f } else { dispatch_async_f });
    }
    submit(q, || {}, dispatch_barrier_sync_f);
    assert_eq!((readers.all.load(Ordering::SeqCst), writers.all.load(Ordering::SeqCst)), (108, 12));
    assert!(!wrong.load(Ordering::SeqCst));
    assert_eq!(writers.most.load(Ordering::SeqCst), 1);
    assert!(readers.most.load(Ordering::SeqCst) > 1);
}

#[test]
fn a_suspended_queue_waits_until_it_is_resumed() {
    for q in [serial(std::ptr::null_mut()), dispatch_queue_create(c"wide".as_ptr(), CONCURRENT)] {
        let ran = Arc::new(AtomicUsize::new(0));
        suspend(q);
        suspend(q);
        for _ in 0..3 {
            let r = ran.clone();
            later(q, move || {
                r.fetch_add(1, Ordering::SeqCst);
            });
        }
        resume(q);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(ran.load(Ordering::SeqCst), 0);
        resume(q);
        wait_for("what was held back", || ran.load(Ordering::SeqCst) == 3);
    }
    let q = dispatch_queue_create(c"later".as_ptr(), dispatch_queue_attr_make_initially_inactive(std::ptr::null()));
    let ran = Arc::new(AtomicBool::new(false));
    let r = ran.clone();
    later(q, move || r.store(true, Ordering::SeqCst));
    std::thread::sleep(Duration::from_millis(20));
    assert!(!ran.load(Ordering::SeqCst));
    dispatch_activate(q);
    dispatch_activate(q);
    wait_for("the queue to start", || ran.load(Ordering::SeqCst));
}

#[test]
fn work_can_ask_where_it_is() {
    static KEY: u8 = 0;
    static ENDED: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn end(v: *mut c_void) {
        ENDED.fetch_add(v as usize, Ordering::SeqCst);
    }
    let key = &raw const KEY as *const c_void;
    let (base, other) = (serial(std::ptr::null_mut()), serial(std::ptr::null_mut()));
    let q = serial(base);
    dispatch_queue_set_specific(base, key, 7 as *mut c_void, end as *const c_void);
    assert!(dispatch_get_specific(key).is_null());
    assert_eq!(dispatch_queue_get_specific(base, key) as usize, 7);
    assert!(dispatch_queue_get_specific(q, key).is_null(), "it is the target's");
    let (at, b, o) = (key as usize, base as usize, other as usize);
    for how in [dispatch_sync_f, dispatch_async_f, dispatch_barrier_async_f] {
        let found = Arc::new(AtomicUsize::new(0));
        let f = found.clone();
        submit(q, move || {
            dispatch_assert_queue(b as *mut c_void);
            dispatch_assert_queue_not(o as *mut c_void);
            f.store(dispatch_get_specific(at as *const c_void) as usize, Ordering::SeqCst);
        }, how);
        wait_for("the answer", || found.load(Ordering::SeqCst) == 7);
    }
    dispatch_queue_set_specific(base, key, 8 as *mut c_void, end as *const c_void);
    wait_for("the old value's end", || ENDED.load(Ordering::SeqCst) == 7);
    dispatch_release(q);
    dispatch_release(base);
    wait_for("the queue's end", || ENDED.load(Ordering::SeqCst) == 15);
}

#[test]
fn threads_that_all_wait_are_joined_by_others() {
    // As many as there are processors wait for one that comes after them.
    let q = dispatch_get_global_queue(0, 0);
    let (gate, through) = (dispatch_semaphore_create(0) as usize, Arc::new(AtomicUsize::new(0)));
    let n = cores() * 2 + 3;
    for _ in 0..n {
        let t = through.clone();
        later(q, move || {
            dispatch_semaphore_wait(gate as *mut c_void, u64::MAX);
            t.fetch_add(1, Ordering::SeqCst);
        });
    }
    later(q, move || {
        for _ in 0..n {
            dispatch_semaphore_signal(gate as *mut c_void);
        }
    });
    wait_for("all to go through", || through.load(Ordering::SeqCst) == n);
}

#[test]
fn threads_are_used_again() {
    let q = dispatch_get_global_queue(0, 0);
    let done = Arc::new(Mutex::new(std::collections::HashSet::new()));
    let count = Arc::new(AtomicUsize::new(0));
    for _ in 0..5000 {
        let (d, c) = (done.clone(), count.clone());
        later(q, move || {
            d.lock().unwrap().insert(gettid());
            c.fetch_add(1, Ordering::SeqCst);
        });
    }
    wait_for("5000 pieces of work", || count.load(Ordering::SeqCst) == 5000);
    let used = done.lock().unwrap().len();
    assert!(used <= cores() * 4 + 40, "{used} threads for short pieces of work");
}

#[test]
fn apply_does_each_once_and_is_done_when_it_returns() {
    for q in [dispatch_get_global_queue(0, 0), std::ptr::null_mut(), serial(std::ptr::null_mut()), dispatch_queue_create(c"wide".as_ptr(), CONCURRENT)] {
        let counts: Vec<AtomicUsize> = (0..1000).map(|_| AtomicUsize::new(0)).collect();
        extern "C" fn count(c: *mut c_void, i: usize) {
            unsafe { &*(c as *const AtomicUsize).add(i) }.fetch_add(1, Ordering::SeqCst);
        }
        dispatch_apply_f(1000, q, counts.as_ptr() as *mut c_void, count);
        assert!(counts.iter().all(|c| c.load(Ordering::SeqCst) == 1));
    }
}

#[test]
fn a_queue_may_wait_for_itself_and_for_its_target() {
    let base = serial(std::ptr::null_mut());
    let q = serial(base) as usize;
    let base = base as usize;
    let done = Arc::new(AtomicBool::new(false));
    let d = done.clone();
    later(q as *mut c_void, move || {
        submit(q as *mut c_void, move || submit(base as *mut c_void, move || d.store(true, Ordering::SeqCst), dispatch_sync_f), dispatch_sync_f);
    });
    wait_for("nested work", || done.load(Ordering::SeqCst));
}

#[test]
fn a_block_can_be_waited_for_and_called_off() {
    use crate::work_blocks::*;
    #[repr(C)]
    struct B {
        isa: usize,
        flags: i32,
        reserved: i32,
        code: extern "C" fn(&B),
        about: &'static [usize; 2],
        count: &'static AtomicUsize,
    }
    static ABOUT: [usize; 2] = [0, std::mem::size_of::<B>()];
    static RAN: AtomicUsize = AtomicUsize::new(0);
    static AFTER: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn run(b: &B) {
        std::thread::sleep(Duration::from_millis(20));
        b.count.fetch_add(1, Ordering::SeqCst);
    }
    let on_stack = |count| B { isa: 0, flags: 0, reserved: 0, code: run, about: &ABOUT, count };
    let at = |b: &B| b as *const B as *mut c_void;
    let q = serial(std::ptr::null_mut());
    let block = dispatch_block_create(0, at(&on_stack(&RAN)));
    dispatch_block_notify(block, q, at(&on_stack(&AFTER)));
    assert_ne!(dispatch_block_wait(block, dispatch_time(0, 1_000_000)), 0, "it has not run");
    dispatch_async(q, block);
    assert_eq!(dispatch_block_wait(block, u64::MAX), 0);
    assert_eq!(RAN.load(Ordering::SeqCst), 1);
    wait_for("the block after it", || AFTER.load(Ordering::SeqCst) == 1);
    let off = dispatch_block_create(0, at(&on_stack(&RAN)));
    dispatch_block_cancel(off);
    assert_eq!((dispatch_block_testcancel(off), dispatch_block_testcancel(block)), (1, 0));
    dispatch_async(q, off);
    assert_eq!(dispatch_block_wait(off, u64::MAX), 0);
    assert_eq!(RAN.load(Ordering::SeqCst), 1);
    block_release(off);
    block_release(block);
}

#[test]
fn once_is_done_before_anyone_goes_on() {
    static P: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    static DONE: AtomicUsize = AtomicUsize::new(0);
    extern "C" fn slow(_: *mut c_void) {
        std::thread::sleep(Duration::from_millis(20));
        DONE.fetch_add(1, Ordering::SeqCst);
    }
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                dispatch_once_f(P.as_ptr().cast(), std::ptr::null_mut(), slow);
                assert_eq!(DONE.load(Ordering::SeqCst), 1);
            });
        }
    });
}
