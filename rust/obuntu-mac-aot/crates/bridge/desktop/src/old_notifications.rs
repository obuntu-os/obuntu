//! `NSUserNotification`, which came before `UserNotifications` and which apps still have.

use crate::posts::{self, Event, Post};
use obuntu_abi_darwin::sync;
use obuntu_abi_foundation::payload::subclass;
use obuntu_abi_foundation::props::{define_class, load, property, store, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_foundation::url_date::{nsdate_from_unix_secs, nsdate_to_unix_secs};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard, OnceLock};

#[derive(Default)]
struct Center {
    delegate: Weak,
    waiting: Vec<(usize, Held)>,
    said: Vec<(u32, Held)>,
    asked: usize,
}
fn center() -> MutexGuard<'static, Center> {
    static CENTER: OnceLock<Mutex<Center>> = OnceLock::new();
    CENTER.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}
fn the_center() -> Id {
    static ONE: OnceLock<usize> = OnceLock::new();
    *ONE.get_or_init(|| send(class("NSUserNotificationCenter"), "new", &[]) as usize) as Id
}
fn text_of(o: Id, key: &'static str) -> String {
    string(load(o, key) as Id).unwrap_or_default()
}
fn is_same(a: Id, b: Id) -> bool {
    let id = text_of(a, "identifier");
    a == b || !id.is_empty() && id == text_of(b, "identifier")
}
extern "C-unwind" fn c_default(_: Id, _: Sel) -> Id {
    the_center()
}
extern "C-unwind" fn c_delegate(_: Id, _: Sel) -> Id {
    center().delegate.get()
}
extern "C-unwind" fn c_set_delegate(_: Id, _: Sel, d: Id) {
    let new = Weak::new(d);
    let old = std::mem::replace(&mut center().delegate, new);
    drop(old);
}
fn all(of: impl Fn(&Center) -> Vec<Held>) -> Id {
    let kept = of(&center());
    array(kept.iter().map(Held::get).collect())
}
extern "C-unwind" fn c_said(_: Id, _: Sel) -> Id {
    all(|c| c.said.iter().map(|s| s.1.clone()).collect())
}
extern "C-unwind" fn c_waiting(_: Id, _: Sel) -> Id {
    all(|c| c.waiting.iter().map(|s| s.1.clone()).collect())
}
extern "C-unwind" fn c_say(_: Id, _: Sel, n: Id) {
    if !n.is_null() {
        say(Held::new(n));
    }
}
extern "C-unwind" fn c_schedule(_: Id, _: Sel, n: Id) {
    if n.is_null() {
        return;
    }
    let when = nsdate_to_unix_secs(load(n, "deliveryDate") as Id).unwrap_or(0.0);
    let kept = Held::new(objc_autorelease(send(n, "copy", &[])));
    let number = {
        let mut c = center();
        c.asked += 1;
        let number = c.asked;
        c.waiting.push((number, kept));
        number
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    extern "C" fn due(number: *mut c_void) {
        let n = {
            let mut c = center();
            let at = c.waiting.iter().position(|w| w.0 == number as usize);
            at.map(|i| c.waiting.remove(i).1)
        };
        if let Some(n) = n {
            say(n);
        }
    }
    let wait = ((when - now).max(0.0) * 1e9).min(9e18) as i64;
    sync::dispatch_after_f(sync::dispatch_time(0, wait), sync::dispatch_get_main_queue(), number as *mut c_void, due);
}
extern "C-unwind" fn c_unschedule(_: Id, _: Sel, n: Id) {
    let gone: Vec<(usize, Held)> = {
        let mut c = center();
        let (gone, stay) = std::mem::take(&mut c.waiting).into_iter().partition(|w| is_same(w.1.get(), n));
        c.waiting = stay;
        gone
    };
    drop(gone);
}
extern "C-unwind" fn c_take_back(_: Id, _: Sel, n: Id) {
    let n = Held::new(n);
    posts::later(move || take_back(|s| is_same(s, n.get())));
}
extern "C-unwind" fn c_take_all_back(_: Id, _: Sel) {
    posts::later(|| take_back(|_| true));
}
fn take_back(which: impl Fn(Id) -> bool) {
    let gone: Vec<(u32, Held)> = {
        let mut c = center();
        let (gone, stay) = std::mem::take(&mut c.said).into_iter().partition(|s| which(s.1.get()));
        c.said = stay;
        gone
    };
    gone.iter().filter(|g| g.0 != 0).for_each(|g| posts::close(g.0));
}

fn say(n: Held) {
    sync::on_main_queue(move || {
        let (o, me) = (n.get(), the_center() as usize);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
        store(o, "actualDeliveryDate", Kind::Strong, objc_autorelease(nsdate_from_unix_secs(now)) as u64);
        let delegate = center().delegate.get();
        let told = "userNotificationCenter:didDeliverNotification:";
        if responds(delegate, told) {
            send(delegate, told, &[me, o as usize]);
        }
        // When the app is looked at it is only kept, unless the app wants it seen.
        let ask = "userNotificationCenter:shouldPresentNotification:";
        let seen = !crate::is_active() || responds(delegate, ask) && asks(delegate, ask, &[me, o as usize]);
        store(o, "presented", Kind::Int, seen as u64);
        let replaces = {
            let mut c = center();
            let at = c.said.iter().position(|s| is_same(s.1.get(), o));
            at.map_or(0, |i| c.said.remove(i).0)
        };
        if !seen {
            center().said.push((0, n));
            return;
        }
        let mut actions = vec![("default".to_owned(), String::new())];
        if load(o, "hasReplyButton") != 0 {
            actions.push(("inline-reply".into(), "Reply".into()));
        }
        let button = text_of(o, "actionButtonTitle");
        if load(o, "hasActionButton") != 0 && !button.is_empty() {
            actions.push(("action".into(), button));
        }
        for a in list(load(o, "additionalActions") as Id) {
            actions.push((format!("more:{}", text_of(a, "identifier")), text_of(a, "title")));
        }
        let parts = [text_of(o, "subtitle"), text_of(o, "informativeText")];
        let post = Post {
            title: text_of(o, "title"),
            body: parts.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n"),
            actions,
            urgency: 1,
            silent: load(o, "soundName") == 0,
            picture: crate::playing::dots(load(o, "contentImage") as Id),
            picture_file: None,
            replaces,
        };
        posts::later(move || {
            let heard = n.clone();
            match posts::show(post, move |e| answered(heard.clone(), e)) {
                Ok(number) => center().said.push((number, n)),
                Err(e) => eprintln!("[obuntu-mac-aot] a notification could not be shown: {e}"),
            }
        });
    });
}
fn answered(n: Held, e: Event) {
    const CONTENTS: u64 = 1;
    const BUTTON: u64 = 2;
    const REPLIED: u64 = 3;
    const MORE: u64 = 4;
    sync::on_main_queue(move || {
        let o = n.get();
        let how = match e {
            Event::Dismissed => return take_back(|s| s == o),
            Event::Action(a) => match a.strip_prefix("more:") {
                Some(id) => {
                    let which = list(load(o, "additionalActions") as Id).into_iter().find(|&a| text_of(a, "identifier") == id);
                    store(o, "additionalActivationAction", Kind::Strong, which.unwrap_or(NIL) as u64);
                    MORE
                }
                None if a == "action" => BUTTON,
                None => {
                    crate::activate();
                    CONTENTS
                }
            },
            Event::Reply(t) => {
                let t = objc_autorelease(send(send(class("NSAttributedString"), "alloc", &[]), "initWithString:", &[text(&t) as usize]));
                store(o, "response", Kind::Copy, t as u64);
                REPLIED
            }
        };
        store(o, "activationType", Kind::Int, how);
        let delegate = center().delegate.get();
        let hear = "userNotificationCenter:didActivateNotification:";
        if responds(delegate, hear) {
            send(delegate, hear, &[the_center() as usize, o as usize]);
        }
    });
}

const COPIED: &[&str] = &["title", "subtitle", "informativeText", "actionButtonTitle", "otherButtonTitle", "userInfo", "deliveryDate", "deliveryTimeZone", "deliveryRepeatInterval", "soundName", "identifier", "contentImage", "responsePlaceholder", "response", "additionalActions"];
const NUMBERS: &[&str] = &["hasActionButton", "hasReplyButton", "activationType"];
extern "C-unwind" fn n_init(o: Id, _: Sel) -> Id {
    store(o, "hasActionButton", Kind::Int, 1);
    o
}
extern "C-unwind" fn n_copy(o: Id, _: Sel, _: usize) -> Id {
    let c = send(class("NSUserNotification"), "new", &[]);
    COPIED.iter().for_each(|k| store(c, k, Kind::Copy, load(o, k)));
    NUMBERS.iter().for_each(|k| store(c, k, Kind::Int, load(o, k)));
    c
}
extern "C-unwind" fn n_no(_: Id, _: Sel) -> bool {
    // None comes from elsewhere.
    false
}
extern "C-unwind" fn a_new(_: Id, _: Sel, id: Id, title: Id) -> Id {
    let a = objc_autorelease(send(class("NSUserNotificationAction"), "new", &[]));
    store(a, "identifier", Kind::Copy, id as u64);
    store(a, "title", Kind::Copy, title as u64);
    a
}
extern "C-unwind" fn a_copy(o: Id, _: Sel, _: usize) -> Id {
    objc_retain(o)
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let root = class("NSObject") as *const _;
    let n = define_class("NSUserNotification", root);
    COPIED.iter().for_each(|k| property(n, k, Kind::Copy, None, 0));
    NUMBERS.iter().for_each(|k| property(n, k, Kind::Int, None, 0));
    property(n, "actualDeliveryDate", Kind::Strong, None, 0);
    property(n, "additionalActivationAction", Kind::Strong, None, 0);
    property(n, "presented", Kind::Int, Some("isPresented"), 0);
    methods(n as Id, &[("init", n_init as P), ("copyWithZone:", n_copy as P), ("isRemote", n_no as P)]);
    let a = define_class("NSUserNotificationAction", root);
    ["identifier", "title"].iter().for_each(|k| property(a, k, Kind::Copy, None, 0));
    methods(a as Id, &[("copyWithZone:", a_copy as P)]);
    class_methods(a as Id, &[("actionWithIdentifier:title:", a_new as P)]);
    let c = subclass("NSUserNotificationCenter", "NSObject");
    class_methods(c, &[("defaultUserNotificationCenter", c_default as P)]);
    methods(c, &[
        ("delegate", c_delegate as P),
        ("setDelegate:", c_set_delegate as P),
        ("deliveredNotifications", c_said as P),
        ("scheduledNotifications", c_waiting as P),
        ("deliverNotification:", c_say as P),
        ("scheduleNotification:", c_schedule as P),
        ("removeScheduledNotification:", c_unschedule as P),
        ("removeDeliveredNotification:", c_take_back as P),
        ("removeAllDeliveredNotifications", c_take_all_back as P),
    ]);
    crate::publish(syms, &["NSUserNotification", "NSUserNotificationAction", "NSUserNotificationCenter"]);
    crate::constants(syms, &[("_NSUserNotificationDefaultSoundName", "DefaultSoundName")]);
}
