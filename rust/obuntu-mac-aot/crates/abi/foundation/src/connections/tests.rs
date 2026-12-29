use super::*;
use obuntu_abi_objc::runtime::{class_addMethod, class_createInstance, objc_allocateClassPair, objc_getClass, objc_registerClassPair};
use std::sync::atomic::{AtomicUsize, Ordering};

extern "C-unwind" fn joined(_: Id, _: Sel, a: Id, n: i32) -> Id {
    text(&format!("{}-{n}", string(a).unwrap()))
}
extern "C-unwind" fn twice(o: Id, _: Sel, who: Id) -> i64 {
    // The other side is asked while it waits for this.
    let _ = o;
    send(who, "seven", &[]) as i64 * 2
}
extern "C-unwind" fn seven(_: Id, _: Sel) -> i64 {
    7
}
extern "C-unwind" fn half(_: Id, _: Sel, x: f64) -> f64 {
    x / 2.0
}
extern "C-unwind" fn fill(_: Id, _: Sel, to: *mut Id, n: *mut i32) -> bool {
    unsafe {
        *to = text("put here");
        *n += 1;
    }
    true
}
extern "C-unwind" fn fails(_: Id, _: Sel) {
    throw("TestException", "on purpose");
}
static HEARD: AtomicUsize = AtomicUsize::new(0);
extern "C-unwind" fn hear(_: Id, _: Sel, n: i32) {
    HEARD.store(n as usize, Ordering::SeqCst);
}
extern "C-unwind" fn quit(_: Id, _: Sel) {
    for c in list(send(class("NSConnection"), "allConnections", &[])) {
        if of(c, |s| s.run_loop) == rl::cf_runloop_get_current() as usize && of(c, |s| s.line.is_some()) {
            end(c);
        }
    }
}

fn kind() -> Id {
    static K: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *K.get_or_init(|| {
        crate::init_foundation_classes();
        let k = objc_allocateClassPair(objc_getClass(c"NSObject".as_ptr()), c"TestFarAway".as_ptr(), 0);
        for (name, f, types) in [
            ("join:with:", joined as P, c"@28@0:8@16i24"),
            ("twice:", twice as P, c"q24@0:8@16"),
            ("seven", seven as P, c"q16@0:8"),
            ("half:", half as P, c"d24@0:8d16"),
            ("fill:count:", fill as P, c"B32@0:8o^@16N^i24"),
            ("fail", fails as P, c"v16@0:8"),
            ("hear:", hear as P, c"Vv20@0:8i16"),
            ("quit", quit as P, c"Vv16@0:8"),
        ] {
            class_addMethod(k, intern_sel(name), f, types.as_ptr());
        }
        objc_registerClassPair(k);
        k as usize
    }) as Id
}

/// A service in a thread of its own, and a connection to it from this one.
fn meet(name: &'static str) -> Id {
    let k = kind() as usize;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        pooled(|| {
            let c = service(NIL, std::ptr::null(), text(name), class_createInstance(k as *const _, 0));
            tx.send(!c.is_null()).unwrap();
            for _ in 0..400 {
                rl::cf_runloop_run_in_mode(text(DEFAULT_MODE), 0.05, true);
            }
        });
    });
    assert!(rx.recv().unwrap(), "it has its name");
    let c = with_name(NIL, std::ptr::null(), text(name), NIL);
    assert!(!c.is_null());
    c
}
fn typed<R>(f: usize) -> R {
    unsafe { std::mem::transmute_copy(&f) }
}

#[test]
fn an_object_elsewhere_is_called_as_if_it_were_here() {
    let _ = kind();
    pooled(|| {
        let c = meet("test-connection-calls");
        let far = root_proxy(c, std::ptr::null());
        assert_eq!(string(send(far, "join:with:", &[text("a") as usize, 5])).as_deref(), Some("a-5"));
        // One of ours goes along, and is asked back.
        let own = class_createInstance(kind() as *const _, 0);
        assert_eq!(send(far, "twice:", &[own as usize]) as i64, 14);
        let half: extern "C-unwind" fn(Id, Sel, f64) -> f64 = typed(obuntu_abi_objc::dispatch::objc_msgSend_x64_trampoline as *const () as usize);
        assert_eq!(half(far, intern_sel("half:"), 5.0), 2.5);
        let (mut o, mut n) = (NIL, 41i32);
        assert!(asks(far, "fill:count:", &[&raw mut o as usize, &raw mut n as usize]));
        assert_eq!((string(o).as_deref(), n), (Some("put here"), 42));
        send(far, "hear:", &[9]);
        assert_eq!(send(far, "seven", &[]) as i64, 7, "what goes later comes later");
        assert_eq!(HEARD.load(Ordering::SeqCst), 9);
        assert!(with_name(NIL, std::ptr::null(), text("nobody-has-this"), NIL).is_null());
        end(c);
    });
}

#[test]
fn what_is_thrown_there_arrives_here() {
    let _ = kind();
    pooled(|| {
        let c = meet("test-connection-throws");
        let far = root_proxy(c, std::ptr::null());
        let e = catching(&mut || {
            send(far, "fail", &[]);
        })
        .expect_err("it throws");
        assert_eq!((string(send(e, "name", &[])).as_deref(), string(send(e, "reason", &[])).as_deref()), (Some("TestException"), Some("on purpose")));
        objc_release(e);
        assert_eq!(send(far, "seven", &[]) as i64, 7, "it goes on afterwards");
        end(c);
    });
}

#[test]
fn an_end_that_goes_is_told_of() {
    let _ = kind();
    pooled(|| {
        let c = meet("test-connection-dies");
        let far = root_proxy(c, std::ptr::null());
        assert_eq!(send(far, "seven", &[]) as i64, 7);
        send(far, "quit", &[]);
        let until = Instant::now() + Duration::from_secs(5);
        while of(c, |s| s.valid) && Instant::now() < until {
            rl::cf_runloop_run_in_mode(text(DEFAULT_MODE), 0.05, true);
        }
        assert!(!of(c, |s| s.valid) && of(c, |s| s.told));
        let r = catching(&mut || {
            send(far, "seven", &[]);
        });
        let e = r.expect_err("there is nobody to answer");
        assert_eq!(string(send(e, "name", &[])).as_deref(), Some("NSObjectInaccessibleException"));
        objc_release(e);
    });
}
