//! `UserNotifications`: what an app has to tell while nobody looks at it, and what is answered.

use crate::posts::{self, Event, Post};
use obuntu_abi_darwin::sync;
use obuntu_abi_foundation::extras::nserror_new;
use obuntu_abi_foundation::payload::subclass;
use obuntu_abi_foundation::props::{define_class, load, property, store, Kind};
use obuntu_abi_foundation::support::*;
use obuntu_abi_foundation::url_date::{nsdate_from_unix_secs, nsdate_to_unix_secs};
use obuntu_abi_objc::blocks::{block_release, host_block};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard};

const DEFAULT: &str = "com.apple.UNNotificationDefaultActionIdentifier";
const DISMISS: &str = "com.apple.UNNotificationDismissActionIdentifier";
const BADGE: u64 = 1;
const SOUND: u64 = 2;
const ALERT: u64 = 4;
const BANNER: u64 = 16;

fn new(name: &str) -> Id {
    objc_autorelease(send(class(name), "new", &[]))
}
fn copy(o: Id, key: &'static str, v: Id) {
    store(o, key, Kind::Copy, v as u64);
}
fn get(o: Id, key: &'static str) -> Id {
    load(o, key) as Id
}
fn text_of(o: Id, key: &'static str) -> String {
    string(get(o, key)).unwrap_or_default()
}
fn number(o: Id, key: &'static str, n: u64) {
    store(o, key, Kind::Int, n);
}

// --- What is said ---

const OBJECTS: &[&str] = &["badge", "sound", "launchImageName", "attachments", "targetContentIdentifier", "summaryArgument", "filterCriteria"];
const TEXTS: &[&str] = &["title", "subtitle", "body", "categoryIdentifier", "threadIdentifier"];
fn copied_content(o: Id, name: &str) -> Id {
    let c = send(class(name), "new", &[]);
    for k in OBJECTS.iter().chain(TEXTS).chain(&["userInfo"]) {
        copy(c, k, send(o, k, &[]));
    }
    number(c, "interruptionLevel", send(o, "interruptionLevel", &[]) as u64);
    store(c, "relevanceScore", Kind::Real, load(o, "relevanceScore"));
    c
}
extern "C-unwind" fn content_init(o: Id, _: Sel) -> Id {
    // What is not said is empty, not nil.
    TEXTS.iter().for_each(|k| copy(o, k, text("")));
    copy(o, "userInfo", send(class("NSDictionary"), "dictionary", &[]));
    copy(o, "attachments", array(vec![]));
    number(o, "interruptionLevel", 1);
    o
}
extern "C-unwind" fn content_copy(o: Id, _: Sel, _: usize) -> Id {
    copied_content(o, "UNNotificationContent")
}
extern "C-unwind" fn content_mutable(o: Id, _: Sel, _: usize) -> Id {
    copied_content(o, "UNMutableNotificationContent")
}

extern "C-unwind" fn sound_named(_: Id, _: Sel, name: Id) -> Id {
    let s = new("UNNotificationSound");
    copy(s, "name", name);
    s
}
extern "C-unwind" fn sound_default(_: Id, _: Sel) -> Id {
    new("UNNotificationSound")
}

extern "C-unwind" fn request_new(_: Id, _: Sel, id: Id, content: Id, trigger: Id) -> Id {
    let r = new("UNNotificationRequest");
    copy(r, "identifier", id);
    copy(r, "content", content);
    store(r, "trigger", Kind::Strong, trigger as u64);
    r
}

extern "C-unwind" fn attachment_new(_: Id, _: Sel, id: Id, url: Id, _: Id, error: *mut Id) -> Id {
    let path = string(send(url, "path", &[])).unwrap_or_default();
    if !std::path::Path::new(&path).is_file() {
        if !error.is_null() {
            const NO_FILE: isize = 100;
            unsafe { *error = objc_autorelease(nserror_new("UNErrorDomain", NO_FILE, "The attachment's file is not there.")) };
        }
        return NIL;
    }
    let a = new("UNNotificationAttachment");
    let id = string(id).filter(|s| !s.is_empty()).unwrap_or_else(|| path.clone());
    copy(a, "identifier", text(&id));
    copy(a, "URL", url);
    let kind = obuntu_abi_foundation::uttypes::of_file(std::path::Path::new(&path)).unwrap_or("public.data".into());
    copy(a, "type", text(&kind));
    a
}

// --- When ---

extern "C-unwind" fn after_time(_: Id, _: Sel, seconds: f64, repeats: bool) -> Id {
    let t = new("UNTimeIntervalNotificationTrigger");
    store(t, "timeInterval", Kind::Real, seconds.to_bits());
    number(t, "repeats", repeats as u64);
    t
}
extern "C-unwind" fn at_date(_: Id, _: Sel, parts: Id, repeats: bool) -> Id {
    let t = new("UNCalendarNotificationTrigger");
    copy(t, "dateComponents", parts);
    number(t, "repeats", repeats as u64);
    t
}
fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}
/// Seconds from now until it is due; `None` if it never is again.
fn due_in(trigger: Id) -> Option<f64> {
    if is_a(trigger, "UNTimeIntervalNotificationTrigger") {
        return Some(f64::from_bits(load(trigger, "timeInterval")).max(0.0));
    }
    let next = nsdate_to_unix_secs(next_date(trigger))?;
    Some((next - now()).max(0.0))
}
fn next_date(trigger: Id) -> Id {
    let parts = get(trigger, "dateComponents");
    if parts.is_null() {
        return NIL;
    }
    let calendar = send(parts, "calendar", &[]);
    let calendar = if calendar.is_null() { send(class("NSCalendar"), "currentCalendar", &[]) } else { calendar };
    const NEXT_TIME: usize = 1024;
    send(calendar, "nextDateAfterDate:matchingComponents:options:", &[objc_autorelease(nsdate_from_unix_secs(now())) as usize, parts as usize, NEXT_TIME])
}
extern "C-unwind" fn time_next(t: Id, _: Sel) -> Id {
    objc_autorelease(nsdate_from_unix_secs(now() + f64::from_bits(load(t, "timeInterval"))))
}
extern "C-unwind" fn date_next(t: Id, _: Sel) -> Id {
    next_date(t)
}

// --- What can be answered ---

fn action(name: &str, id: Id, title: Id, options: usize, icon: Id) -> Id {
    let a = new(name);
    copy(a, "identifier", id);
    copy(a, "title", title);
    number(a, "options", options as u64);
    store(a, "icon", Kind::Strong, icon as u64);
    a
}
extern "C-unwind" fn action_new(_: Id, _: Sel, id: Id, title: Id, options: usize) -> Id {
    action("UNNotificationAction", id, title, options, NIL)
}
extern "C-unwind" fn action_icon(_: Id, _: Sel, id: Id, title: Id, options: usize, icon: Id) -> Id {
    action("UNNotificationAction", id, title, options, icon)
}
fn text_action(id: Id, title: Id, options: usize, icon: Id, button: Id, hint: Id) -> Id {
    let a = action("UNTextInputNotificationAction", id, title, options, icon);
    copy(a, "textInputButtonTitle", button);
    copy(a, "textInputPlaceholder", hint);
    a
}
extern "C-unwind" fn input_new(_: Id, _: Sel, id: Id, title: Id, options: usize, button: Id, hint: Id) -> Id {
    text_action(id, title, options, NIL, button, hint)
}
extern "C-unwind" fn input_icon(_: Id, _: Sel, id: Id, title: Id, options: usize, icon: Id, button: Id, hint: Id) -> Id {
    text_action(id, title, options, icon, button, hint)
}
extern "C-unwind" fn icon_named(_: Id, _: Sel, name: Id) -> Id {
    let i = new("UNNotificationActionIcon");
    copy(i, "name", name);
    i
}
fn category(id: Id, actions: Id, intents: Id, hidden: Id, summary: Id, options: usize) -> Id {
    let c = new("UNNotificationCategory");
    let empty = |s: Id| if s.is_null() { text("") } else { s };
    copy(c, "identifier", id);
    copy(c, "actions", if actions.is_null() { array(vec![]) } else { actions });
    copy(c, "intentIdentifiers", if intents.is_null() { array(vec![]) } else { intents });
    copy(c, "hiddenPreviewsBodyPlaceholder", empty(hidden));
    copy(c, "categorySummaryFormat", empty(summary));
    number(c, "options", options as u64);
    c
}
extern "C-unwind" fn category_new(_: Id, _: Sel, id: Id, actions: Id, intents: Id, options: usize) -> Id {
    category(id, actions, intents, NIL, NIL, options)
}
extern "C-unwind" fn category_hidden(_: Id, _: Sel, id: Id, actions: Id, intents: Id, hidden: Id, options: usize) -> Id {
    category(id, actions, intents, hidden, NIL, options)
}
extern "C-unwind" fn category_summary(_: Id, _: Sel, id: Id, actions: Id, intents: Id, hidden: Id, summary: Id, options: usize) -> Id {
    category(id, actions, intents, hidden, summary, options)
}

// --- The center ---

#[derive(Default)]
struct Center {
    delegate: Weak,
    categories: Held,
    /// What is to be said later, by its place in the order of requests.
    waiting: Vec<(u64, Held)>,
    /// `UNNotification`s that were said, with their numbers at the service, or 0.
    said: Vec<(u32, Held)>,
    asked: u64,
}
fn center() -> MutexGuard<'static, Center> {
    static CENTER: std::sync::OnceLock<Mutex<Center>> = std::sync::OnceLock::new();
    CENTER.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}
fn the_center() -> Id {
    static ONE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *ONE.get_or_init(|| send(class("UNUserNotificationCenter"), "new", &[]) as usize) as Id
}
fn request_of(n: Id) -> Id {
    get(n, "request")
}
fn id_of(request: Id) -> String {
    text_of(request, "identifier")
}

/// Calls a block an app gave, on another thread as is promised, once.
fn tell(block: Id, args: impl Fn() -> Vec<u64> + Send + 'static) {
    let block = keep_block(block);
    if block.get().is_null() {
        return;
    }
    posts::later(move || {
        call(block.get(), &args());
    });
}

extern "C-unwind" fn c_current(_: Id, _: Sel) -> Id {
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
extern "C-unwind" fn c_no(_: Id, _: Sel) -> bool {
    // The desktop's service shows no views of an app's.
    false
}
extern "C-unwind" fn c_authorize(_: Id, _: Sel, _: usize, done: Id) {
    let block = keep_block(done);
    if block.get().is_null() {
        return;
    }
    posts::later(move || {
        let there = posts::abilities().is_some();
        const NOT_ALLOWED: isize = 1;
        let error = if there { NIL } else { objc_autorelease(nserror_new("UNErrorDomain", NOT_ALLOWED, "There is no notification service on this desktop.")) };
        call(block.get(), &[there as u64, error as u64]);
    });
}
extern "C-unwind" fn c_settings(_: Id, _: Sel, done: Id) {
    tell(done, || {
        let s = new("UNNotificationSettings");
        const DENIED: u64 = 1;
        const AUTHORIZED: u64 = 2;
        const ENABLED: u64 = 2;
        let can = posts::abilities();
        number(s, "authorizationStatus", if can.is_some() { AUTHORIZED } else { DENIED });
        for k in ["badgeSetting", "alertSetting", "notificationCenterSetting", "lockScreenSetting", "timeSensitiveSetting"] {
            number(s, k, if can.is_some() { ENABLED } else { DENIED });
        }
        let sounds = can.is_some_and(|c| c.iter().any(|c| c == "sound"));
        number(s, "soundSetting", if sounds { ENABLED } else { 0 });
        number(s, "alertStyle", 1);
        vec![s as u64]
    });
}
extern "C-unwind" fn c_set_categories(_: Id, _: Sel, all: Id) {
    let new = Held::new(objc_autorelease(send(all, "copy", &[])));
    let old = std::mem::replace(&mut center().categories, new);
    drop(old);
}
extern "C-unwind" fn c_categories(_: Id, _: Sel, done: Id) {
    tell(done, || {
        let all = center().categories.clone();
        vec![if all.get().is_null() { send(class("NSSet"), "set", &[]) } else { all.get() } as u64]
    });
}
fn category_of(content: Id) -> Id {
    let wanted = text_of(content, "categoryIdentifier");
    let all = center().categories.clone();
    if wanted.is_empty() || all.get().is_null() {
        return NIL;
    }
    list(send(all.get(), "allObjects", &[])).into_iter().find(|&c| text_of(c, "identifier") == wanted).unwrap_or(NIL)
}

extern "C-unwind" fn c_add(_: Id, _: Sel, request: Id, done: Id) {
    let content = get(request, "content");
    if request.is_null() || content.is_null() {
        return;
    }
    let trigger = get(request, "trigger");
    let kept = Held::new(request);
    if trigger.is_null() || is_a(trigger, "UNPushNotificationTrigger") {
        present(kept);
    } else {
        // One with the same name takes its place.
        let name = id_of(request);
        let n = {
            let mut c = center();
            c.waiting.retain(|w| id_of(w.1.get()) != name);
            c.asked += 1;
            let n = c.asked;
            c.waiting.push((n, kept));
            n
        };
        wait_for(n, trigger);
    }
    tell(done, || vec![0]);
}
fn wait_for(n: u64, trigger: Id) {
    let Some(seconds) = due_in(trigger) else {
        center().waiting.retain(|w| w.0 != n);
        return;
    };
    extern "C" fn due(n: *mut c_void) {
        let n = n as u64;
        let Some(request) = center().waiting.iter().find(|w| w.0 == n).map(|w| w.1.clone()) else { return };
        let trigger = get(request.get(), "trigger");
        if load(trigger, "repeats") != 0 {
            wait_for(n, trigger);
        } else {
            center().waiting.retain(|w| w.0 != n);
        }
        present(request);
    }
    let when = sync::dispatch_time(0, (seconds * 1e9).min(9e18) as i64);
    sync::dispatch_after_f(when, sync::dispatch_get_main_queue(), n as *mut c_void, due);
}

/// Says it, or asks the app how when it is being looked at.
fn present(request: Held) {
    sync::on_main_queue(move || {
        let note = Held::new(new("UNNotification"));
        store(note.get(), "request", Kind::Strong, request.get() as u64);
        store(note.get(), "date", Kind::Strong, objc_autorelease(nsdate_from_unix_secs(now())) as u64);
        let ask = "userNotificationCenter:willPresentNotification:withCompletionHandler:";
        if !crate::is_active() {
            return say(note, ALERT | SOUND | BADGE);
        }
        let delegate = center().delegate.get();
        if !responds(delegate, ask) {
            return say(note, 0);
        }
        let kept = note.clone();
        let answer = host_block(1, move |a| say(kept.clone(), a[0]));
        send(delegate, ask, &[the_center() as usize, note.get() as usize, answer as usize]);
        block_release(answer);
    });
}
fn say(note: Held, how: u64) {
    let request = request_of(note.get());
    let content = get(request, "content");
    let badge = get(content, "badge");
    if how & BADGE != 0 && !badge.is_null() {
        set_badge(send(badge, "integerValue", &[]) as isize);
    }
    let name = id_of(request);
    let replaces = {
        let mut c = center();
        let at = c.said.iter().position(|s| id_of(request_of(s.1.get())) == name);
        at.map_or(0, |i| c.said.remove(i).0)
    };
    if how & (ALERT | BANNER) == 0 {
        center().said.push((0, note));
        return;
    }
    let category = category_of(content);
    let mut actions = vec![("default".to_owned(), String::new())];
    for a in list(get(category, "actions")) {
        // A person's answer comes from the service's own field, so there can be one.
        let id = if is_a(a, "UNTextInputNotificationAction") { "inline-reply".into() } else { text_of(a, "identifier") };
        actions.push((id, text_of(a, "title")));
    }
    let is_picture = |a: &Id| ["public.png", "public.jpeg", "com.compuserve.gif"].contains(&text_of(*a, "type").as_str());
    let picture_file = list(get(content, "attachments")).into_iter().find(is_picture).and_then(|a| string(send(get(a, "URL"), "path", &[])));
    let (subtitle, body) = (text_of(content, "subtitle"), text_of(content, "body"));
    let post = Post {
        title: text_of(content, "title"),
        body: [subtitle, body].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n"),
        actions,
        urgency: match load(content, "interruptionLevel") {
            0 => 0,
            3 => 2,
            _ => 1,
        },
        silent: how & SOUND == 0 || get(content, "sound").is_null(),
        picture: None,
        picture_file,
        replaces,
    };
    let heard = note.clone();
    posts::later(move || match posts::show(post, move |e| answered(heard.clone(), e)) {
        Ok(n) => center().said.push((n, note)),
        Err(e) => eprintln!("[obuntu-mac-aot] a notification could not be shown: {e}"),
    });
}
/// Has the app hear what the person did.
fn answered(note: Held, e: Event) {
    const TELLS_DISMISSAL: u64 = 1;
    sync::on_main_queue(move || {
        let request = request_of(note.get());
        let category = category_of(get(request, "content"));
        center().said.retain(|s| s.1.get() != note.get());
        let (id, written) = match e {
            Event::Dismissed if load(category, "options") & TELLS_DISMISSAL == 0 => return,
            Event::Dismissed => (DISMISS.to_owned(), None),
            Event::Action(a) if a == "default" => (DEFAULT.to_owned(), None),
            Event::Action(a) => (a, None),
            Event::Reply(t) => {
                let input = list(get(category, "actions")).into_iter().find(|&a| is_a(a, "UNTextInputNotificationAction"));
                (input.map(|a| text_of(a, "identifier")).unwrap_or_default(), Some(t))
            }
        };
        const FOREGROUND: u64 = 4;
        let action = list(get(category, "actions")).into_iter().find(|&a| text_of(a, "identifier") == id);
        if id == DEFAULT || action.is_some_and(|a| load(a, "options") & FOREGROUND != 0) {
            crate::activate();
        }
        let r = new(if written.is_some() { "UNTextInputNotificationResponse" } else { "UNNotificationResponse" });
        store(r, "notification", Kind::Strong, note.get() as u64);
        copy(r, "actionIdentifier", text(&id));
        if let Some(t) = written {
            copy(r, "userText", text(&t));
        }
        let delegate = center().delegate.get();
        let hear = "userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:";
        if responds(delegate, hear) {
            let done = host_block(0, |_| ());
            send(delegate, hear, &[the_center() as usize, r as usize, done as usize]);
            block_release(done);
        }
    });
}

fn names(all: Id) -> Vec<String> {
    list(all).into_iter().filter_map(string).collect()
}
extern "C-unwind" fn c_pending(_: Id, _: Sel, done: Id) {
    tell(done, || {
        let all: Vec<Held> = center().waiting.iter().map(|w| w.1.clone()).collect();
        vec![array(all.iter().map(Held::get).collect()) as u64]
    });
}
extern "C-unwind" fn c_forget_pending(_: Id, _: Sel, all: Id) {
    let all = names(all);
    center().waiting.retain(|w| !all.contains(&id_of(w.1.get())));
}
extern "C-unwind" fn c_forget_all_pending(_: Id, _: Sel) {
    let all = std::mem::take(&mut center().waiting);
    drop(all);
}
extern "C-unwind" fn c_delivered(_: Id, _: Sel, done: Id) {
    tell(done, || {
        let all: Vec<Held> = center().said.iter().map(|s| s.1.clone()).collect();
        vec![array(all.iter().map(Held::get).collect()) as u64]
    });
}
fn take_back(which: impl Fn(&str) -> bool + Send + 'static) {
    // After those that are on their way.
    posts::later(move || {
        let mut gone = Vec::new();
        center().said.retain(|s| {
            let take = which(&id_of(request_of(s.1.get())));
            if take {
                gone.push(s.0);
            }
            !take
        });
        gone.into_iter().filter(|&n| n != 0).for_each(posts::close);
    });
}
extern "C-unwind" fn c_take_back(_: Id, _: Sel, all: Id) {
    let all = names(all);
    take_back(move |n| all.iter().any(|a| a == n));
}
extern "C-unwind" fn c_take_all_back(_: Id, _: Sel) {
    take_back(|_| true);
}
fn set_badge(n: isize) {
    sync::on_main_queue(move || {
        let label = if n == 0 { NIL } else { text(&n.to_string()) };
        send(send(crate::application(), "dockTile", &[]), "setBadgeLabel:", &[label as usize]);
    });
}
extern "C-unwind" fn c_badge(_: Id, _: Sel, n: isize, done: Id) {
    set_badge(n);
    tell(done, || vec![0]);
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let define = |name: &str, parent: &str| define_class(name, class(parent) as *const _);
    let copies = |c, keys: &[&'static str]| keys.iter().for_each(|k| property(c, k, Kind::Copy, None, 0));
    let numbers = |c, keys: &[&'static str]| keys.iter().for_each(|k| property(c, k, Kind::Int, None, 0));

    let c = define("UNNotificationContent", "NSObject");
    copies(c, OBJECTS);
    copies(c, TEXTS);
    copies(c, &["userInfo"]);
    numbers(c, &["interruptionLevel"]);
    property(c, "relevanceScore", Kind::Real, None, 0);
    methods(c as Id, &[("init", content_init as P), ("copyWithZone:", content_copy as P), ("mutableCopyWithZone:", content_mutable as P)]);
    define("UNMutableNotificationContent", "UNNotificationContent");

    let c = define("UNNotificationSound", "NSObject");
    copies(c, &["name"]);
    methods(c as Id, &[("copyWithZone:", kept as P)]);
    class_methods(c as Id, &[("defaultSound", sound_default as P), ("defaultCriticalSound", sound_default as P), ("defaultRingtoneSound", sound_default as P), ("soundNamed:", sound_named as P), ("criticalSoundNamed:", sound_named as P), ("ringtoneSoundNamed:", sound_named as P)]);

    let c = define("UNNotificationRequest", "NSObject");
    copies(c, &["identifier", "content"]);
    property(c, "trigger", Kind::Strong, None, 0);
    methods(c as Id, &[("copyWithZone:", kept as P)]);
    class_methods(c as Id, &[("requestWithIdentifier:content:trigger:", request_new as P)]);

    let c = define("UNNotificationAttachment", "NSObject");
    copies(c, &["identifier", "URL", "type"]);
    methods(c as Id, &[("copyWithZone:", kept as P)]);
    class_methods(c as Id, &[("attachmentWithIdentifier:URL:options:error:", attachment_new as P)]);

    let c = define("UNNotificationTrigger", "NSObject");
    numbers(c, &["repeats"]);
    methods(c as Id, &[("copyWithZone:", kept as P)]);
    let c = define("UNTimeIntervalNotificationTrigger", "UNNotificationTrigger");
    property(c, "timeInterval", Kind::Real, None, 0);
    methods(c as Id, &[("nextTriggerDate", time_next as P)]);
    class_methods(c as Id, &[("triggerWithTimeInterval:repeats:", after_time as P)]);
    let c = define("UNCalendarNotificationTrigger", "UNNotificationTrigger");
    copies(c, &["dateComponents"]);
    methods(c as Id, &[("nextTriggerDate", date_next as P)]);
    class_methods(c as Id, &[("triggerWithDateMatchingComponents:repeats:", at_date as P)]);
    subclass("UNPushNotificationTrigger", "UNNotificationTrigger");

    let c = define("UNNotificationActionIcon", "NSObject");
    copies(c, &["name"]);
    class_methods(c as Id, &[("iconWithSystemImageName:", icon_named as P), ("iconWithTemplateImageName:", icon_named as P)]);
    let c = define("UNNotificationAction", "NSObject");
    copies(c, &["identifier", "title"]);
    numbers(c, &["options"]);
    property(c, "icon", Kind::Strong, None, 0);
    methods(c as Id, &[("copyWithZone:", kept as P)]);
    class_methods(c as Id, &[("actionWithIdentifier:title:options:", action_new as P), ("actionWithIdentifier:title:options:icon:", action_icon as P)]);
    let c = define("UNTextInputNotificationAction", "UNNotificationAction");
    copies(c, &["textInputButtonTitle", "textInputPlaceholder"]);
    class_methods(c as Id, &[
        ("actionWithIdentifier:title:options:textInputButtonTitle:textInputPlaceholder:", input_new as P),
        ("actionWithIdentifier:title:options:icon:textInputButtonTitle:textInputPlaceholder:", input_icon as P),
    ]);
    let c = define("UNNotificationCategory", "NSObject");
    copies(c, &["identifier", "actions", "intentIdentifiers", "hiddenPreviewsBodyPlaceholder", "categorySummaryFormat"]);
    numbers(c, &["options"]);
    methods(c as Id, &[("copyWithZone:", kept as P)]);
    class_methods(c as Id, &[
        ("categoryWithIdentifier:actions:intentIdentifiers:options:", category_new as P),
        ("categoryWithIdentifier:actions:intentIdentifiers:hiddenPreviewsBodyPlaceholder:options:", category_hidden as P),
        ("categoryWithIdentifier:actions:intentIdentifiers:hiddenPreviewsBodyPlaceholder:categorySummaryFormat:options:", category_summary as P),
    ]);

    let c = define("UNNotification", "NSObject");
    property(c, "date", Kind::Strong, None, 0);
    property(c, "request", Kind::Strong, None, 0);
    methods(c as Id, &[("copyWithZone:", kept as P)]);
    let c = define("UNNotificationResponse", "NSObject");
    property(c, "notification", Kind::Strong, None, 0);
    copies(c, &["actionIdentifier"]);
    methods(c as Id, &[("copyWithZone:", kept as P)]);
    let c = define("UNTextInputNotificationResponse", "UNNotificationResponse");
    copies(c, &["userText"]);
    let c = define("UNNotificationSettings", "NSObject");
    numbers(c, &["authorizationStatus", "soundSetting", "badgeSetting", "alertSetting", "notificationCenterSetting", "lockScreenSetting", "carPlaySetting", "alertStyle", "showPreviewsSetting", "criticalAlertSetting", "providesAppNotificationSettings", "announcementSetting", "timeSensitiveSetting", "scheduledDeliverySetting", "directMessagesSetting"]);
    methods(c as Id, &[("copyWithZone:", kept as P)]);

    let c = subclass("UNUserNotificationCenter", "NSObject");
    class_methods(c, &[("currentNotificationCenter", c_current as P)]);
    methods(c, &[
        ("delegate", c_delegate as P),
        ("setDelegate:", c_set_delegate as P),
        ("supportsContentExtensions", c_no as P),
        ("requestAuthorizationWithOptions:completionHandler:", c_authorize as P),
        ("getNotificationSettingsWithCompletionHandler:", c_settings as P),
        ("setNotificationCategories:", c_set_categories as P),
        ("getNotificationCategoriesWithCompletionHandler:", c_categories as P),
        ("addNotificationRequest:withCompletionHandler:", c_add as P),
        ("getPendingNotificationRequestsWithCompletionHandler:", c_pending as P),
        ("removePendingNotificationRequestsWithIdentifiers:", c_forget_pending as P),
        ("removeAllPendingNotificationRequests", c_forget_all_pending as P),
        ("getDeliveredNotificationsWithCompletionHandler:", c_delivered as P),
        ("removeDeliveredNotificationsWithIdentifiers:", c_take_back as P),
        ("removeAllDeliveredNotifications", c_take_all_back as P),
        ("setBadgeCount:withCompletionHandler:", c_badge as P),
    ]);
    crate::publish(syms, &[
        "UNNotificationContent", "UNMutableNotificationContent", "UNNotificationSound", "UNNotificationRequest", "UNNotificationAttachment", "UNNotificationTrigger",
        "UNTimeIntervalNotificationTrigger", "UNCalendarNotificationTrigger", "UNPushNotificationTrigger", "UNNotificationActionIcon", "UNNotificationAction",
        "UNTextInputNotificationAction", "UNNotificationCategory", "UNNotification", "UNNotificationResponse", "UNTextInputNotificationResponse", "UNNotificationSettings",
        "UNUserNotificationCenter",
    ]);
    crate::constants(syms, &[("_UNNotificationDefaultActionIdentifier", DEFAULT), ("_UNNotificationDismissActionIdentifier", DISMISS), ("_UNErrorDomain", "UNErrorDomain"), ("_UNNotificationAttachmentOptionsTypeHintKey", "UNNotificationAttachmentOptionsTypeHintKey"), ("_UNNotificationAttachmentOptionsThumbnailHiddenKey", "UNNotificationAttachmentOptionsThumbnailHiddenKey")]);
}
/// What cannot change is its own copy.
extern "C-unwind" fn kept(o: Id, _: Sel, _: usize) -> Id {
    objc_retain(o)
}
