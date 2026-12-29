//! `NSPort` and `NSMachPort`: a port on a run loop, whose messages go to a delegate. Many are
//! there only to keep a thread's run loop waiting.
//!
//! Not provided: `NSPortMessage`, `NSSocketPort` and distributed objects.

use crate::support::*;
use obuntu_abi_darwin::{mach_ipc, runloop, sysctl};
use obuntu_abi_objc::dispatch::objc_release;
use std::ffi::c_void;

const GONE: &str = "NSPortDidBecomeInvalidNotification";
/// `NSMachPortDeallocate…`: what goes with the object.
const SEND_RIGHT: usize = 1;
const RECEIVE_RIGHT: usize = 2;

#[derive(Default)]
struct Port {
    cf: usize,
    delegate: Weak,
    also: usize,
}
impl Drop for Port {
    fn drop(&mut self) {
        if self.cf != 0 {
            let name = runloop::cf_mach_port_get_port(self.cf as Id);
            runloop::cf_mach_port_invalidate(self.cf as Id);
            sysctl::cf_release(self.cf as Id);
            let_go(name, self.also);
        }
    }
}
fn let_go(name: u32, what: usize) {
    const THIS_TASK: u32 = 1;
    const SEND: u32 = 0;
    const RECEIVE: u32 = 1;
    for (bit, right) in [(SEND_RIGHT, SEND), (RECEIVE_RIGHT, RECEIVE)] {
        if what & bit != 0 {
            mach_ipc::mach_port_mod_refs(THIS_TASK, name, right, -1);
        }
    }
}
/// A message came: `-[NSMachPortDelegate handleMachMessage:]` gets it as it is.
extern "C" fn news(_cf: *mut c_void, message: *mut c_void, _size: isize, o: Id) {
    let to = with::<Port, _>(o, |p| p.delegate.held());
    if responds(to.get(), "handleMachMessage:") {
        pooled(|| send(to.get(), "handleMachMessage:", &[message as usize]));
    }
}
/// Fills in one that was only just allocated; a name of 0 is for a new port.
fn set_up(o: Id, name: u32, also: usize) -> Id {
    let context = [0, o as usize, 0, 0, 0];
    let mut unused = false;
    let f = news as *const () as *const c_void;
    let cf = if name == 0 { runloop::cf_mach_port_create(std::ptr::null(), f, context.as_ptr().cast(), &mut unused) } else { runloop::cf_mach_port_create_with_port(std::ptr::null(), name, f, context.as_ptr().cast(), &mut unused) };
    if cf.is_null() {
        objc_release(o);
        return NIL;
    }
    with::<Port, _>(o, |p| (p.cf, p.also) = (cf as usize, also));
    o
}
fn new(c: Id, name: u32, also: usize) -> Id {
    // `NSPort` itself gives one of the usual kind.
    let c = if c == class("NSPort") { class("NSMachPort") } else { c };
    objc_autorelease(set_up(send(c, "alloc", &[]), name, also))
}
extern "C-unwind" fn port(c: Id, _: Sel) -> Id {
    new(c, 0, 0)
}
extern "C-unwind" fn with_name(c: Id, _: Sel, name: u32) -> Id {
    new(c, name, SEND_RIGHT | RECEIVE_RIGHT)
}
extern "C-unwind" fn with_name_and(c: Id, _: Sel, name: u32, also: usize) -> Id {
    new(c, name, also)
}
extern "C-unwind" fn init(o: Id, _: Sel) -> Id {
    set_up(o, 0, 0)
}
extern "C-unwind" fn init_name(o: Id, _: Sel, name: u32) -> Id {
    set_up(o, name, SEND_RIGHT | RECEIVE_RIGHT)
}
extern "C-unwind" fn init_name_and(o: Id, _: Sel, name: u32, also: usize) -> Id {
    set_up(o, name, also)
}
fn cf_of(o: Id) -> Id {
    with::<Port, _>(o, |p| p.cf) as Id
}
extern "C-unwind" fn name(o: Id, _: Sel) -> u32 {
    runloop::cf_mach_port_get_port(cf_of(o))
}
extern "C-unwind" fn is_valid(o: Id, _: Sel) -> bool {
    runloop::cf_mach_port_is_valid(cf_of(o))
}
extern "C-unwind" fn invalidate(o: Id, s: Sel) {
    if is_valid(o, s) {
        let name = name(o, s);
        runloop::cf_mach_port_invalidate(cf_of(o));
        let_go(name, with::<Port, _>(o, |p| std::mem::take(&mut p.also)));
        notify(GONE, o, NIL);
    }
}
extern "C-unwind" fn delegate(o: Id, _: Sel) -> Id {
    objc_autorelease(objc_retain(with::<Port, _>(o, |p| p.delegate.held()).get()))
}
extern "C-unwind" fn set_delegate(o: Id, _: Sel, d: Id) {
    let new = Weak::new(d);
    let old = with::<Port, _>(o, |p| std::mem::replace(&mut p.delegate, new));
    drop(old);
}
fn on_loop(o: Id, l: Id, mode: Id, f: extern "C" fn(*mut c_void, *mut c_void, *const c_void)) {
    let s = runloop::cf_mach_port_create_runloop_source(std::ptr::null(), cf_of(o), 0);
    if !s.is_null() {
        f(send(l, "getCFRunLoop", &[]), s, mode);
        sysctl::cf_release(s);
    }
}
extern "C-unwind" fn schedule(o: Id, _: Sel, l: Id, mode: Id) {
    on_loop(o, l, mode, runloop::cf_runloop_add_source);
}
extern "C-unwind" fn unschedule(o: Id, _: Sel, l: Id, mode: Id) {
    on_loop(o, l, mode, runloop::cf_runloop_remove_source);
}

pub(crate) fn register() {
    let base = define::<Port>("NSPort", "NSObject");
    class_methods(base, &[("port", port as P)]);
    methods(base, &[
        ("init", init as P),
        ("isValid", is_valid as P),
        ("invalidate", invalidate as P),
        ("delegate", delegate as P),
        ("setDelegate:", set_delegate as P),
        ("scheduleInRunLoop:forMode:", schedule as P),
        ("removeFromRunLoop:forMode:", unschedule as P),
    ]);
    let c = crate::payload::subclass("NSMachPort", "NSPort") as Id;
    class_methods(c, &[("portWithMachPort:", with_name as P), ("portWithMachPort:options:", with_name_and as P)]);
    methods(c, &[("initWithMachPort:", init_name as P), ("initWithMachPort:options:", init_name_and as P), ("machPort", name as P)]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_darwin::mach_ipc_broker::{MACH_MSG_TYPE_COPY_SEND, MACH_SEND_MSG};
    use std::sync::atomic::{AtomicI32, Ordering};

    static HEARD: AtomicI32 = AtomicI32::new(0);
    extern "C-unwind" fn hear(_: Id, _: Sel, m: *const mach_ipc::MachMsgHeader) {
        HEARD.store(unsafe { (*m).msgh_id }, Ordering::SeqCst);
    }
    #[test]
    fn a_port_keeps_a_run_loop_waiting_and_brings_messages() {
        crate::init_foundation_classes();
        let c = crate::payload::subclass("PortTestListener", "NSObject") as Id;
        methods(c, &[("handleMachMessage:", hear as P)]);
        let c = c as usize;
        std::thread::spawn(move || pooled(|| {
            let l = send(class("NSRunLoop"), "currentRunLoop", &[]);
            let mode = text("kCFRunLoopDefaultMode");
            let until = |s: f64| crate::url_date::nsdate_from_reference(runloop::cf_absolute_time_now() + s) as usize;
            // Nothing could come, so it does not wait.
            assert!(!asks(l, "runMode:beforeDate:", &[mode as usize, until(60.0)]));
            let p = send(class("NSMachPort"), "port", &[]);
            let d = Held::owned(send(c as Id, "new", &[]));
            send(p, "setDelegate:", &[d.get() as usize]);
            send(l, "addPort:forMode:", &[p as usize, mode as usize]);
            let from = std::time::Instant::now();
            assert!(asks(l, "runMode:beforeDate:", &[mode as usize, until(0.05)]));
            assert!(from.elapsed().as_secs_f64() > 0.04);
            let to = send(p, "machPort", &[]) as usize as u32;
            let mut m = mach_ipc::MachMsgHeader { msgh_bits: MACH_MSG_TYPE_COPY_SEND, msgh_size: 24, msgh_remote_port: to, msgh_local_port: 0, msgh_voucher_port: 0, msgh_id: 77 };
            assert_eq!(mach_ipc::mach_msg(&mut m, MACH_SEND_MSG, 24, 0, 0, 0, 0), 0);
            assert!(asks(l, "runMode:beforeDate:", &[mode as usize, until(5.0)]));
            assert_eq!(HEARD.load(Ordering::SeqCst), 77);
            send(l, "removePort:forMode:", &[p as usize, mode as usize]);
            assert!(!asks(l, "runMode:beforeDate:", &[mode as usize, until(60.0)]));
            send(p, "invalidate", &[]);
            assert!(!asks(p, "isValid", &[]));
        }))
        .join()
        .unwrap();
    }
}
