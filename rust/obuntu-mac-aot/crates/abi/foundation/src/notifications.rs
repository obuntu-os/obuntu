//! `NSNotification` and the centers that pass them on: within the app, between apps
//! (`NSDistributedNotificationCenter`) and Darwin's, which are only names.
//!
//! What goes between apps is carried by whoever [`set_carrier`] names; without one it reaches
//! this app alone.

use crate::payload::{pin_immortal, subclass};
use crate::support::*;
use obuntu_abi_darwin::{notify, queues};
use obuntu_abi_objc::blocks::host_block;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

// ---------------------------------------------------------------- Notifications

#[derive(Default, Clone)]
struct Notification {
    name: String,
    object: Held,
    info: Held,
}
/// A new autoreleased one.
pub fn notification(name: &str, object: Id, info: Id) -> Id {
    make(class("NSNotification"), Notification { name: name.into(), object: Held::new(object), info: Held::new(info) })
}
extern "C-unwind" fn n_new(_: Id, _: Sel, name: Id, object: Id) -> Id {
    notification(&string(name).unwrap_or_default(), object, NIL)
}
extern "C-unwind" fn n_new_info(_: Id, _: Sel, name: Id, object: Id, info: Id) -> Id {
    notification(&string(name).unwrap_or_default(), object, info)
}
extern "C-unwind" fn n_init(this: Id, _: Sel, name: Id, object: Id, info: Id) -> Id {
    let new = Notification { name: string(name).unwrap_or_default(), object: Held::new(object), info: Held::new(info) };
    with::<Notification, _>(this, |n| *n = new);
    this
}
fn read(this: Id) -> Notification {
    with::<Notification, _>(this, |n| n.clone())
}
extern "C-unwind" fn n_name(this: Id, _: Sel) -> Id {
    text(&read(this).name)
}
extern "C-unwind" fn n_object(this: Id, _: Sel) -> Id {
    with::<Notification, _>(this, |n| n.object.get())
}
extern "C-unwind" fn n_info(this: Id, _: Sel) -> Id {
    with::<Notification, _>(this, |n| n.info.get())
}
extern "C-unwind" fn n_equal(this: Id, _: Sel, other: Id) -> bool {
    if this == other || !is_a(other, "NSNotification") {
        return this == other;
    }
    let (a, b) = (read(this), read(other));
    let same = |x: Id, y: Id| x == y || !x.is_null() && asks(x, "isEqual:", &[y as usize]);
    a.name == b.name && same(a.object.get(), b.object.get()) && same(a.info.get(), b.info.get())
}
extern "C-unwind" fn n_hash(this: Id, _: Sel) -> usize {
    read(this).name.bytes().fold(5381, |h: usize, b| h.wrapping_mul(33) ^ b as usize)
}
extern "C-unwind" fn n_description(this: Id, _: Sel) -> Id {
    let n = read(this);
    let say = |o: Id| string(send(o, "description", &[]));
    let object = say(n.object.get()).map_or(String::new(), |o| format!("; object = {o}"));
    let info = say(n.info.get()).map_or(String::new(), |i| format!("; userInfo = {i}"));
    text(&format!("{this:p} {{name = {}{object}{info}}}", n.name))
}

// ---------------------------------------------------------------- Centers

#[derive(Clone)]
enum How {
    Method(usize),
    /// And the operation queue it is for.
    Block(Held, Held),
    /// Of Core Foundation.
    Function(usize),
}
/// Whose notifications are wanted.
#[derive(Clone, PartialEq)]
enum From {
    Anyone,
    Object(usize),
    /// Between apps an object is a text.
    Text(String),
}
#[derive(Clone)]
struct Observer {
    observer: usize,
    /// Nil once the observer is gone: apps need not say so.
    alive: Option<Weak>,
    how: How,
    name: Option<String>,
    from: From,
    /// `NSNotificationSuspensionBehavior`.
    behavior: usize,
}
#[derive(Clone, Copy, Default, PartialEq)]
enum Reach {
    #[default]
    App,
    Session,
    Darwin,
}
const DROP: usize = 1;
const COALESCE: usize = 2;
const DELIVER: usize = 4;
#[derive(Default)]
struct Center {
    reach: Reach,
    observers: Vec<Observer>,
    suspended: bool,
    /// What waits for the end of that: for whom, and what.
    held: Vec<(usize, String, Held, Held)>,
    /// The tokens of names of Darwin that are listened to.
    names: HashMap<String, i32>,
}

/// Carries a name, an object's text and a property list to other apps; false if it cannot.
type Carrier = fn(&str, Option<&str>, Option<&str>) -> bool;
static CARRIER: OnceLock<(Carrier, fn(&str))> = OnceLock::new();
/// Names who carries notifications between apps, and is told of the names apps here wait for.
pub fn set_carrier(carry: Carrier, wanted: fn(&str)) {
    let _ = CARRIER.set((carry, wanted));
}

static WANTED: OnceLock<fn(&str)> = OnceLock::new();
/// Names who is told of the names that this app listens to within itself: what brings news from
/// elsewhere starts only when somebody wants it.
pub fn set_wanted(f: fn(&str)) {
    let _ = WANTED.set(f);
}

fn center(which: Reach) -> Id {
    static ALL: OnceLock<[usize; 3]> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        [("NSNotificationCenter", Reach::App), ("NSDistributedNotificationCenter", Reach::Session), ("OBDarwinNotificationCenter", Reach::Darwin)]
            .map(|(name, reach)| pin_immortal(crate::payload::alloc_with_payload(class(name) as *const _, Mutex::new(Center { reach, ..Default::default() }))) as usize)
    });
    all[which as usize] as Id
}
extern "C-unwind" fn c_default(_: Id, _: Sel) -> Id {
    center(Reach::App)
}
extern "C-unwind" fn c_distributed(_: Id, _: Sel) -> Id {
    center(Reach::Session)
}
extern "C-unwind" fn c_of_type(_: Id, _: Sel, _kind: Id) -> Id {
    center(Reach::Session)
}

fn add(this: Id, observer: Id, how: How, name: Option<String>, object: Id, behavior: usize) {
    let reach = with::<Center, _>(this, |c| c.reach);
    let from = match reach {
        _ if object.is_null() => From::Anyone,
        Reach::Session => From::Text(string(object).unwrap_or_default()),
        Reach::App => From::Object(object as usize),
        Reach::Darwin => From::Anyone,
    };
    let alive = (matches!(how, How::Method(_)) && obuntu_abi_objc::runtime::is_objc_instance(observer)).then(|| Weak::new(observer));
    let new = Observer { observer: observer as usize, alive, how, name: name.clone(), from, behavior };
    with::<Center, _>(this, |c| c.observers.push(new));
    match (reach, name) {
        (Reach::App, Some(n)) => {
            if let Some(f) = WANTED.get() {
                f(&n);
            }
        }
        (Reach::Session, Some(n)) => {
            if let Some(c) = CARRIER.get() {
                c.1(&n);
            }
        }
        (Reach::Darwin, Some(n)) if !with::<Center, _>(this, |c| c.names.contains_key(&n)) => {
            let own = n.clone();
            let token = notify::listen(&n, move |_| {
                let own = own.clone();
                queues::on_main_queue(move || pooled(|| deliver(center(Reach::Darwin), &own, NIL, NIL, true)));
            });
            with::<Center, _>(this, |c| c.names.insert(n, token));
        }
        _ => {}
    }
}
extern "C-unwind" fn c_add(this: Id, _: Sel, observer: Id, sel: Sel, name: Id, object: Id) {
    if !observer.is_null() && !sel.is_null() {
        add(this, observer, How::Method(sel as usize), string(name), object, COALESCE);
    }
}
extern "C-unwind" fn c_add_behavior(this: Id, _: Sel, observer: Id, sel: Sel, name: Id, object: Id, behavior: usize) {
    if !observer.is_null() && !sel.is_null() {
        add(this, observer, How::Method(sel as usize), string(name), object, behavior);
    }
}
extern "C-unwind" fn c_add_block(this: Id, _: Sel, name: Id, object: Id, queue: Id, block: Id) -> Id {
    if block.is_null() {
        return NIL;
    }
    let token = objc_autorelease(send(class("NSObject"), "new", &[]));
    // The center keeps the token for as long as it is there.
    objc_retain(token);
    add(this, token, How::Block(keep_block(block), Held::new(queue)), string(name), object, COALESCE);
    token
}
fn remove(this: Id, observer: usize, name: Option<String>, object: Id) {
    let session = with::<Center, _>(this, |c| c.reach) == Reach::Session;
    let from = if object.is_null() { None } else { Some(if session { From::Text(string(object).unwrap_or_default()) } else { From::Object(object as usize) }) };
    let gone: Vec<Observer> = with::<Center, _>(this, |c| {
        let is = |o: &Observer| o.observer == observer && (name.is_none() || o.name == name) && from.as_ref().is_none_or(|f| o.from == *f);
        let (gone, kept) = std::mem::take(&mut c.observers).into_iter().partition(is);
        c.observers = kept;
        gone
    });
    for o in &gone {
        if let How::Block(..) = o.how {
            obuntu_abi_objc::dispatch::objc_release(o.observer as Id);
        }
    }
}
extern "C-unwind" fn c_remove(this: Id, _: Sel, observer: Id) {
    if !observer.is_null() {
        remove(this, observer as usize, None, NIL);
    }
}
extern "C-unwind" fn c_remove_some(this: Id, _: Sel, observer: Id, name: Id, object: Id) {
    if !observer.is_null() {
        remove(this, observer as usize, string(name), object);
    }
}

fn call_one(this: Id, o: &Observer, n: Id) {
    match &o.how {
        How::Method(sel) => {
            let kept = o.alive.as_ref().map(Weak::held);
            if kept.as_ref().is_none_or(|k| !k.get().is_null()) {
                obuntu_abi_objc::runtime::objc_msgSend(o.observer as Id, *sel as Sel, n as usize, 0, 0, 0);
            }
        }
        How::Block(block, queue) => {
            let q = queue.get();
            let main = send(class("NSOperationQueue"), "mainQueue", &[]);
            let here = q.is_null() || q == send(class("NSOperationQueue"), "currentQueue", &[]) || q == main && obuntu_abi_darwin::runloop::is_main_thread();
            if here {
                call(block.get(), &[n as u64]);
                return;
            }
            // On its queue, and the one who posts waits for it.
            let (block, note) = (block.clone(), Held::new(n));
            let b = host_block(0, move |_| {
                call(block.get(), &[note.get() as u64]);
            });
            let op = send(class("NSBlockOperation"), "blockOperationWithBlock:", &[b as usize]);
            obuntu_abi_objc::blocks::block_release(b);
            send(q, "addOperation:", &[op as usize]);
            send(op, "waitUntilFinished", &[]);
        }
        How::Function(f) => {
            let n = read(n);
            let name = text(&n.name);
            obuntu_abi_darwin::guest_call::call_c(*f, &[this as u64, o.observer as u64, name as u64, n.object.get() as u64, n.info.get() as u64]);
        }
    }
}
/// Passes a notification to those who wait for it, now.
fn deliver(this: Id, name: &str, object: Id, info: Id, immediately: bool) {
    let new = Notification { name: name.into(), object: Held::new(object), info: Held::new(info) };
    // It goes when all have heard it, and lets go of who posted it then.
    let n = Held::owned(crate::payload::alloc_with_payload(class("NSNotification") as *const _, Mutex::new(new)));
    pass(this, n.get(), immediately);
}
fn pass(this: Id, n: Id, immediately: bool) {
    let Notification { name, object, .. } = read(n);
    let object = object.get();
    let said = string(object);
    let (all, suspended) = with::<Center, _>(this, |c| {
        // Those that are gone are forgotten along the way.
        c.observers.retain(|o| o.alive.as_ref().is_none_or(|a| !a.is_gone()));
        let is = |o: &&Observer| {
            o.name.as_ref().is_none_or(|n| *n == name)
                && match &o.from {
                    From::Anyone => true,
                    From::Object(f) => *f == object as usize,
                    From::Text(t) => said.as_deref() == Some(t),
                }
        };
        (c.observers.iter().filter(is).cloned().collect::<Vec<_>>(), c.suspended && !immediately)
    });
    for o in &all {
        if !suspended || o.behavior == DELIVER {
            call_one(this, o, n);
        } else if o.behavior != DROP {
            let new = (o.observer, name.clone(), Held::new(object), Held::new(n));
            let old = with::<Center, _>(this, |c| {
                let same = |h: &(usize, String, Held, Held)| o.behavior == COALESCE && h.0 == new.0 && h.1 == new.1 && string(h.2.get()) == said;
                let old = c.held.iter().position(same).map(|i| c.held.remove(i));
                c.held.push(new);
                old
            });
            drop(old);
        }
    }
}
extern "C-unwind" fn c_post(this: Id, _: Sel, n: Id) {
    if n.is_null() {
        return;
    }
    match with::<Center, _>(this, |c| c.reach) {
        Reach::App => pass(this, n, true),
        _ => {
            let n = read(n);
            post(this, &n.name, n.object.get(), n.info.get(), false);
        }
    }
}
fn post(this: Id, name: &str, object: Id, info: Id, immediately: bool) {
    match with::<Center, _>(this, |c| c.reach) {
        Reach::App => deliver(this, name, object, info, true),
        Reach::Darwin => notify::post(name),
        Reach::Session => {
            let said = string(object);
            let list = if info.is_null() { None } else { to_xml(info) };
            if let Some(c) = CARRIER.get() {
                c.0(name, said.as_deref(), list.as_deref());
            }
            heard(name, said.as_deref(), list.as_deref(), immediately);
        }
    }
}
/// A notification from another app, or this one: to those who wait for it, on the main thread.
pub fn heard(name: &str, object: Option<&str>, info: Option<&str>, immediately: bool) {
    let [name, object, info] = [Some(name), object, info].map(|t| t.map(str::to_owned));
    queues::on_main_queue(move || {
        pooled(|| {
            let object = object.map_or(NIL, |o| text(&o));
            deliver(center(Reach::Session), &name.unwrap_or_default(), object, info.map_or(NIL, |i| from_xml(&i)), immediately);
        })
    });
}
fn to_xml(list: Id) -> Option<String> {
    const XML: usize = 100;
    let d = send(class("NSPropertyListSerialization"), "dataWithPropertyList:format:options:error:", &[list as usize, XML, 0, 0]);
    let t = objc_autorelease(send(send(class("NSString"), "alloc", &[]), "initWithData:encoding:", &[d as usize, 4]));
    if d.is_null() { None } else { string(t) }
}
fn from_xml(t: &str) -> Id {
    let d = send(text(t), "dataUsingEncoding:", &[4]);
    send(class("NSPropertyListSerialization"), "propertyListWithData:options:format:error:", &[d as usize, 0, 0, 0])
}
extern "C-unwind" fn c_post_name(this: Id, _: Sel, name: Id, object: Id) {
    post(this, &string(name).unwrap_or_default(), object, NIL, false);
}
extern "C-unwind" fn c_post_info(this: Id, _: Sel, name: Id, object: Id, info: Id) {
    post(this, &string(name).unwrap_or_default(), object, info, false);
}
extern "C-unwind" fn c_post_now(this: Id, _: Sel, name: Id, object: Id, info: Id, immediately: bool) {
    post(this, &string(name).unwrap_or_default(), object, info, immediately);
}
extern "C-unwind" fn c_post_options(this: Id, _: Sel, name: Id, object: Id, info: Id, options: usize) {
    post(this, &string(name).unwrap_or_default(), object, info, options & 1 != 0);
}
extern "C-unwind" fn c_suspended(this: Id, _: Sel) -> bool {
    with::<Center, _>(this, |c| c.suspended)
}
extern "C-unwind" fn c_suspend(this: Id, _: Sel, on: bool) {
    let held = with::<Center, _>(this, |c| {
        c.suspended = on;
        if on { Vec::new() } else { std::mem::take(&mut c.held) }
    });
    for (observer, _, _, n) in held {
        let to = with::<Center, _>(this, |c| c.observers.iter().find(|o| o.observer == observer).cloned());
        if let Some(o) = to {
            call_one(this, &o, n.get());
        }
    }
}

// ---------------------------------------------------------------- Core Foundation

extern "C" fn cf_local() -> Id {
    center(Reach::App)
}
extern "C" fn cf_distributed() -> Id {
    center(Reach::Session)
}
extern "C" fn cf_darwin() -> Id {
    center(Reach::Darwin)
}
extern "C" fn cf_add(this: Id, observer: Id, f: usize, name: Id, object: Id, behavior: usize) {
    if !this.is_null() && f != 0 {
        add(this, observer, How::Function(f), string(name), object, behavior);
    }
}
extern "C" fn cf_remove(this: Id, observer: Id, name: Id, object: Id) {
    if !this.is_null() {
        remove(this, observer as usize, string(name), object);
    }
}
extern "C" fn cf_remove_all(this: Id, observer: Id) {
    if !this.is_null() {
        remove(this, observer as usize, None, NIL);
    }
}
extern "C" fn cf_post(this: Id, name: Id, object: Id, info: Id, immediately: bool) {
    if !this.is_null() {
        post(this, &string(name).unwrap_or_default(), object, info, immediately);
    }
}
extern "C" fn cf_post_options(this: Id, name: Id, object: Id, info: Id, options: usize) {
    cf_post(this, name, object, info, options & 1 != 0);
}
extern "C" fn cf_type() -> usize {
    CENTER_TYPE
}
const CENTER_TYPE: usize = 260;

pub fn register() {
    let n = define::<Notification>("NSNotification", "NSObject");
    class_methods(n, &[("notificationWithName:object:", n_new as P), ("notificationWithName:object:userInfo:", n_new_info as P)]);
    methods(n, &[
        ("initWithName:object:userInfo:", n_init as P),
        ("name", n_name as P),
        ("object", n_object as P),
        ("userInfo", n_info as P),
        ("isEqual:", n_equal as P),
        ("hash", n_hash as P),
        ("description", n_description as P),
        ("copyWithZone:", same as P),
    ]);
    let c = define::<Center>("NSNotificationCenter", "NSObject");
    class_methods(c, &[("defaultCenter", c_default as P)]);
    methods(c, &[
        ("addObserver:selector:name:object:", c_add as P),
        ("addObserverForName:object:queue:usingBlock:", c_add_block as P),
        ("removeObserver:", c_remove as P),
        ("removeObserver:name:object:", c_remove_some as P),
        ("postNotification:", c_post as P),
        ("postNotificationName:object:", c_post_name as P),
        ("postNotificationName:object:userInfo:", c_post_info as P),
    ]);
    let c = subclass("NSDistributedNotificationCenter", "NSNotificationCenter") as Id;
    class_methods(c, &[("defaultCenter", c_distributed as P), ("notificationCenterForType:", c_of_type as P)]);
    methods(c, &[
        ("addObserver:selector:name:object:suspensionBehavior:", c_add_behavior as P),
        ("postNotificationName:object:userInfo:deliverImmediately:", c_post_now as P),
        ("postNotificationName:object:userInfo:options:", c_post_options as P),
        ("suspended", c_suspended as P),
        ("setSuspended:", c_suspend as P),
    ]);
    subclass("OBDarwinNotificationCenter", "NSNotificationCenter");
    crate::toll_free::add_type("NSNotificationCenter", CENTER_TYPE);
}
pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    let c = class("NSDistributedNotificationCenter");
    syms.insert("_OBJC_CLASS_$_NSDistributedNotificationCenter", c as usize);
    syms.insert("_OBJC_METACLASS_$_NSDistributedNotificationCenter", obuntu_abi_objc::runtime::object_getClass(c) as usize);
    let functions: &[(&'static str, P)] = &[
        ("_CFNotificationCenterGetLocalCenter", cf_local as P),
        ("_CFNotificationCenterGetDistributedCenter", cf_distributed as P),
        ("_CFNotificationCenterGetDarwinNotifyCenter", cf_darwin as P),
        ("_CFNotificationCenterAddObserver", cf_add as P),
        ("_CFNotificationCenterRemoveObserver", cf_remove as P),
        ("_CFNotificationCenterRemoveEveryObserver", cf_remove_all as P),
        ("_CFNotificationCenterPostNotification", cf_post as P),
        ("_CFNotificationCenterPostNotificationWithOptions", cf_post_options as P),
        ("_CFNotificationCenterGetTypeID", cf_type as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    static HEARD: AtomicUsize = AtomicUsize::new(0);
    extern "C-unwind" fn hear(_: Id, _: Sel, n: Id) {
        assert_eq!(string(send(n, "name", &[])).as_deref(), Some("TestGone"));
        HEARD.fetch_add(1, Ordering::SeqCst);
    }
    fn until(what: &str, f: impl Fn() -> bool) {
        let from = std::time::Instant::now();
        while !f() {
            assert!(from.elapsed().as_secs() < 10, "still waits for {what}");
            obuntu_abi_darwin::runloop::cf_runloop_pump_once(obuntu_abi_darwin::runloop::cf_runloop_get_main());
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn an_observer_that_is_gone_is_not_called() {
        crate::init_foundation_classes();
        let c = subclass("TestObserverThatGoes", "NSObject") as Id;
        methods(c, &[("hear:", hear as P)]);
        let center = send(class("NSNotificationCenter"), "defaultCenter", &[]);
        let sel = obuntu_abi_objc::selector::intern_sel("hear:") as usize;
        let o = send(c, "new", &[]);
        send(center, "addObserver:selector:name:object:", &[o as usize, sel, text("TestGone") as usize, 0]);
        let n = send(class("NSNotification"), "notificationWithName:object:", &[text("TestGone") as usize, 0]);
        send(center, "postNotification:", &[n as usize]);
        assert_eq!(HEARD.load(Ordering::SeqCst), 1);
        obuntu_abi_objc::dispatch::objc_release(o);
        send(center, "postNotification:", &[n as usize]);
        assert_eq!(HEARD.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn apps_hear_each_other_by_name_and_text() {
        crate::init_foundation_classes();
        let center = send(class("NSDistributedNotificationCenter"), "defaultCenter", &[]);
        let count = Arc::new(AtomicUsize::new(0));
        let own = count.clone();
        let b = host_block(1, move |a| {
            let info = send(a[0] as Id, "userInfo", &[]);
            assert_eq!(string(send(info, "objectForKey:", &[text("k") as usize])).as_deref(), Some("v"));
            assert_eq!(string(send(a[0] as Id, "object", &[])).as_deref(), Some("me"));
            own.fetch_add(1, Ordering::SeqCst);
        });
        let token = send(center, "addObserverForName:object:queue:usingBlock:", &[text("TestBetween") as usize, text("me") as usize, 0, b as usize]);
        // As it comes from another app: not for someone else, and for us.
        let list = to_xml(send(class("NSDictionary"), "dictionaryWithObject:forKey:", &[text("v") as usize, text("k") as usize])).unwrap();
        heard("TestBetween", Some("you"), Some(&list), false);
        heard("TestBetween", Some("me"), Some(&list), false);
        until("the notification", || count.load(Ordering::SeqCst) == 1);
        // One of many waits while the app is not to be bothered.
        send(center, "setSuspended:", &[1]);
        heard("TestBetween", Some("me"), Some(&list), false);
        heard("TestBetween", Some("me"), Some(&list), false);
        let passed = Arc::new(AtomicUsize::new(0));
        let own = passed.clone();
        queues::on_main_queue(move || { own.store(1, Ordering::SeqCst); });
        until("the main queue", || passed.load(Ordering::SeqCst) == 1);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        send(center, "setSuspended:", &[0]);
        assert_eq!(count.load(Ordering::SeqCst), 2);
        send(center, "removeObserver:", &[token as usize]);
    }

    #[test]
    fn a_block_runs_on_its_queue() {
        crate::init_foundation_classes();
        let center = send(class("NSNotificationCenter"), "defaultCenter", &[]);
        let q = send(class("NSOperationQueue"), "new", &[]);
        let there = Arc::new(Mutex::new(None));
        let own = there.clone();
        let b = host_block(1, move |_| *own.lock().unwrap() = Some(std::thread::current().id()));
        send(center, "addObserverForName:object:queue:usingBlock:", &[text("TestQueued") as usize, 0, q as usize, b as usize]);
        send(center, "postNotificationName:object:", &[text("TestQueued") as usize, 0]);
        // It ran by the time posting is over, elsewhere.
        assert!(there.lock().unwrap().is_some_and(|t| t != std::thread::current().id()));
    }
}
