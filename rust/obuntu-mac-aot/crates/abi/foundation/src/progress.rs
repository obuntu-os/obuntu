//! `NSProgress`: how far work has come, with parts that make up a whole.

use crate::support::*;
use std::cell::RefCell;
use std::sync::Mutex;

#[derive(Default)]
struct Progress {
    total: i64,
    done: i64,
    /// Parts still going, each with the units of this whole it stands for.
    parts: Vec<(Held, i64)>,
    whole: Weak,
    cancelled: bool,
    paused: bool,
    not_cancellable: bool,
    pausable: bool,
    on_cancel: Held,
    on_pause: Held,
    on_resume: Held,
    info: Held,
    description: Held,
    more: Held,
}
fn state<R>(this: Id, f: impl FnOnce(&mut Progress) -> R) -> R {
    with::<Progress, _>(this, f)
}
fn counts(this: Id) -> (i64, i64) {
    state(this, |p| (p.done, p.total))
}
fn is_finished((done, total): (i64, i64)) -> bool {
    total > 0 && done >= total || total == 0 && done > 0
}
fn is_indeterminate((done, total): (i64, i64)) -> bool {
    total < 0 || done < 0 || total == 0 && done == 0
}
fn fraction(this: Id) -> f64 {
    let (done, total, parts) = state(this, |p| (p.done, p.total, p.parts.clone()));
    if is_indeterminate((done, total)) {
        return 0.0;
    }
    if total == 0 {
        return 1.0;
    }
    (done as f64 + parts.iter().map(|(p, units)| *units as f64 * fraction(p.get())).sum::<f64>()) / total as f64
}
/// Changes `this`, telling observers of it and of the wholes it is part of.
fn change(this: Id, keys: &[&str], f: impl FnOnce(&mut Progress)) {
    let keys: Vec<Id> = keys.iter().chain(&["fractionCompleted", "finished", "indeterminate", "localizedDescription", "localizedAdditionalDescription"]).map(|k| text(k)).collect();
    let mut wholes = vec![];
    let mut at = state(this, |p| p.whole.clone()).get();
    while !at.is_null() {
        wholes.push(at);
        at = state(at, |p| p.whole.clone()).get();
    }
    let fraction_key = [text("fractionCompleted"), text("localizedDescription")];
    let tell = |m: &str| {
        for &k in &keys {
            send(this, m, &[k as usize]);
        }
        for &w in &wholes {
            for &k in &fraction_key {
                send(w, m, &[k as usize]);
            }
        }
    };
    tell("willChangeValueForKey:");
    state(this, f);
    tell("didChangeValueForKey:");
    if is_finished(counts(this)) {
        finish_part(this);
    }
}
/// A finished part counts as done in its whole, and is its part no more.
fn finish_part(this: Id) {
    let whole = state(this, |p| std::mem::take(&mut p.whole)).get();
    if whole.is_null() {
        return;
    }
    let part = state(whole, |p| p.parts.iter().position(|c| c.0.get() == this).map(|i| p.parts.remove(i)));
    if let Some((_, units)) = &part {
        change(whole, &["completedUnitCount"], |p| p.done += units);
    }
}
fn attach(part: Id, whole: Id, units: i64) {
    if part.is_null() || whole.is_null() {
        return;
    }
    let held = Held::new(part);
    state(part, |p| p.whole = Weak::new(whole));
    let (cancelled, paused) = state(whole, |p| {
        p.parts.push((held, units));
        (p.cancelled, p.paused)
    });
    if cancelled {
        send(part, "cancel", &[]);
    } else if paused {
        send(part, "pause", &[]);
    }
    if is_finished(counts(part)) {
        finish_part(part);
    }
}

struct Current {
    progress: Held,
    units: i64,
    used: bool,
}
thread_local!(static CURRENT: RefCell<Vec<Current>> = const { RefCell::new(Vec::new()) });
fn current() -> Id {
    CURRENT.with_borrow(|c| c.last().map_or(NIL, |c| c.progress.get()))
}
/// Makes a new progress the part of the current one that is waited for.
fn join_current(part: Id) {
    let place = CURRENT.with_borrow_mut(|c| c.last_mut().filter(|c| !c.used).map(|c| {
        c.used = true;
        (c.progress.clone(), c.units)
    }));
    if let Some((whole, units)) = place {
        attach(part, whole.get(), units);
    }
}
fn new(class: Id, total: i64) -> Id {
    make(class, Progress { total, ..Progress::default() })
}
extern "C-unwind" fn p_current(_: Id, _: Sel) -> Id {
    current()
}
extern "C-unwind" fn p_make(class: Id, _: Sel, total: i64) -> Id {
    let p = new(class, total);
    join_current(p);
    p
}
extern "C-unwind" fn p_make_discrete(class: Id, _: Sel, total: i64) -> Id {
    new(class, total)
}
extern "C-unwind" fn p_make_part(class: Id, _: Sel, total: i64, whole: Id, units: i64) -> Id {
    let p = new(class, total);
    attach(p, whole, units);
    p
}
extern "C-unwind" fn p_init(this: Id, _: Sel) -> Id {
    state(this, |_| ());
    this
}
extern "C-unwind" fn p_init_whole(this: Id, _: Sel, whole: Id, info: Id) -> Id {
    let info = Held::new(objc_autorelease(send(info, "mutableCopy", &[])));
    state(this, |p| p.info = info);
    if !whole.is_null() && whole == current() {
        join_current(this);
    }
    this
}
extern "C-unwind" fn p_add(this: Id, _: Sel, part: Id, units: i64) {
    attach(part, this, units);
}
extern "C-unwind" fn p_become(this: Id, _: Sel, units: i64) {
    let progress = Held::new(this);
    CURRENT.with_borrow_mut(|c| c.push(Current { progress, units, used: false }));
}
extern "C-unwind" fn p_resign(this: Id, _: Sel) {
    let last = CURRENT.with_borrow_mut(|c| if c.last().is_some_and(|c| c.progress.get() == this) { c.pop() } else { None });
    match last {
        // Work that reported nothing is done now.
        Some(c) if !c.used => change(this, &["completedUnitCount"], |p| p.done += c.units),
        Some(_) => (),
        None => crate::extras::raise("NSInternalInconsistencyException", "NSProgress was not the current progress of this thread"),
    }
}
extern "C-unwind" fn p_perform(this: Id, s: Sel, units: i64, block: Id) {
    p_become(this, s, units);
    call(block, &[]);
    p_resign(this, s);
}
extern "C-unwind" fn p_total(this: Id, _: Sel) -> i64 {
    counts(this).1
}
extern "C-unwind" fn p_set_total(this: Id, _: Sel, n: i64) {
    change(this, &["totalUnitCount"], |p| p.total = n);
}
extern "C-unwind" fn p_done(this: Id, _: Sel) -> i64 {
    counts(this).0
}
extern "C-unwind" fn p_set_done(this: Id, _: Sel, n: i64) {
    change(this, &["completedUnitCount"], |p| p.done = n);
}
extern "C-unwind" fn p_fraction(this: Id, _: Sel) -> f64 {
    fraction(this)
}
extern "C-unwind" fn p_finished(this: Id, _: Sel) -> bool {
    is_finished(counts(this))
}
extern "C-unwind" fn p_indeterminate(this: Id, _: Sel) -> bool {
    is_indeterminate(counts(this))
}

/// Cancels, pauses or resumes a progress and its parts, each calling its handler.
fn order(this: Id, key: &str, message: &str, set: fn(&mut Progress) -> bool, handler: fn(&Progress) -> &Held) {
    let k = text(key) as usize;
    send(this, "willChangeValueForKey:", &[k]);
    let (changed, block, parts) = state(this, |p| (set(p), handler(p).clone(), p.parts.clone()));
    send(this, "didChangeValueForKey:", &[k]);
    if changed {
        call(block.get(), &[]);
    }
    for p in &parts {
        send(p.0.get(), message, &[]);
    }
}
extern "C-unwind" fn p_cancel(this: Id, _: Sel) {
    order(this, "cancelled", "cancel", |p| !std::mem::replace(&mut p.cancelled, true), |p| &p.on_cancel);
}
extern "C-unwind" fn p_pause(this: Id, _: Sel) {
    order(this, "paused", "pause", |p| !std::mem::replace(&mut p.paused, true), |p| &p.on_pause);
}
extern "C-unwind" fn p_resume(this: Id, _: Sel) {
    order(this, "paused", "resume", |p| std::mem::replace(&mut p.paused, false), |p| &p.on_resume);
}
macro_rules! flags {
    ($($get:ident $set:ident |$p:ident, $v:ident| $read:expr, $write:expr;)*) => { $(
        extern "C-unwind" fn $get(this: Id, _: Sel) -> bool {
            state(this, |$p| $read)
        }
        #[allow(dead_code)]
        extern "C-unwind" fn $set(this: Id, _: Sel, $v: bool) {
            state(this, |$p| $write);
        }
    )* };
}
flags! {
    p_cancellable p_set_cancellable |p, v| !p.not_cancellable, p.not_cancellable = !v;
    p_pausable p_set_pausable |p, v| p.pausable, p.pausable = v;
}
extern "C-unwind" fn p_cancelled(this: Id, _: Sel) -> bool {
    state(this, |p| p.cancelled)
}
extern "C-unwind" fn p_paused(this: Id, _: Sel) -> bool {
    state(this, |p| p.paused)
}
macro_rules! handlers {
    ($($get:ident $set:ident $field:ident;)*) => { $(
        extern "C-unwind" fn $get(this: Id, _: Sel) -> Id {
            state(this, |p| p.$field.clone()).get()
        }
        extern "C-unwind" fn $set(this: Id, _: Sel, block: Id) {
            let block = keep_block(block);
            let _old = state(this, |p| std::mem::replace(&mut p.$field, block));
        }
    )* };
}
handlers! {
    p_on_cancel p_set_on_cancel on_cancel;
    p_on_pause p_set_on_pause on_pause;
    p_on_resume p_set_on_resume on_resume;
}
extern "C-unwind" fn p_set_description(this: Id, _: Sel, s: Id) {
    let s = Held::new(objc_autorelease(send(s, "copy", &[])));
    change(this, &[], |p| p.description = s);
}
extern "C-unwind" fn p_description(this: Id, _: Sel) -> Id {
    let own = state(this, |p| p.description.clone()).get();
    if !own.is_null() {
        return own;
    }
    if p_indeterminate(this, std::ptr::null()) {
        return text("");
    }
    text(&format!("{}% completed", (fraction(this) * 100.0).floor()))
}
extern "C-unwind" fn p_set_more(this: Id, _: Sel, s: Id) {
    let s = Held::new(objc_autorelease(send(s, "copy", &[])));
    change(this, &[], |p| p.more = s);
}
extern "C-unwind" fn p_more(this: Id, _: Sel) -> Id {
    let own = state(this, |p| p.more.clone()).get();
    if !own.is_null() {
        return own;
    }
    let (done, total) = counts(this);
    if is_indeterminate((done, total)) {
        return text("");
    }
    let done = done + state(this, |p| p.parts.clone()).iter().map(|(p, n)| (*n as f64 * fraction(p.get())) as i64).sum::<i64>();
    let number = |n: i64| {
        let n = objc_autorelease(crate::values::nsnumber_int(n));
        string(send(class("NSNumberFormatter"), "localizedStringFromNumber:numberStyle:", &[n as usize, 1])).unwrap_or_default()
    };
    text(&format!("{} of {}", number(done), number(total)))
}

// --- What kind of work it is, kept with the user info

fn info(this: Id) -> Id {
    let new = Held::new(send(class("NSMutableDictionary"), "dictionary", &[]));
    state(this, |p| {
        if p.info.get().is_null() {
            p.info = new;
        }
        p.info.clone()
    })
    .get()
}
extern "C-unwind" fn p_info(this: Id, _: Sel) -> Id {
    info(this)
}
extern "C-unwind" fn p_set_info(this: Id, _: Sel, v: Id, key: Id) {
    let i = info(this);
    if v.is_null() { send(i, "removeObjectForKey:", &[key as usize]) } else { send(i, "setObject:forKey:", &[v as usize, key as usize]) };
}
macro_rules! in_info {
    ($($get:ident $set:ident $key:literal;)*) => { $(
        extern "C-unwind" fn $get(this: Id, _: Sel) -> Id {
            send(info(this), "objectForKey:", &[text($key) as usize])
        }
        extern "C-unwind" fn $set(this: Id, s: Sel, v: Id) {
            p_set_info(this, s, v, text($key));
        }
    )* };
}
in_info! {
    p_operation p_set_operation "NSProgressFileOperationKindKey";
    p_url p_set_url "NSProgressFileURLKey";
    p_files p_set_files "NSProgressFileTotalCountKey";
    p_files_done p_set_files_done "NSProgressFileCompletedCountKey";
    p_left p_set_left "NSProgressEstimatedTimeRemainingKey";
    p_speed p_set_speed "NSProgressThroughputKey";
    p_kind p_set_kind "NSProgressKindKey";
}

// --- Progress of files, for others in the program that ask after them

struct Subscriber {
    token: usize,
    path: String,
    block: Held,
    /// What to call when each progress it was told of ends.
    ends: Vec<(usize, Held)>,
}
static PUBLISHED: Mutex<(Vec<(Weak, String)>, Vec<Subscriber>)> = Mutex::new((Vec::new(), Vec::new()));
fn published<R>(f: impl FnOnce(&mut Vec<(Weak, String)>, &mut Vec<Subscriber>) -> R) -> R {
    let mut p = PUBLISHED.lock().unwrap_or_else(|e| e.into_inner());
    let (a, b) = &mut *p;
    f(a, b)
}
fn path_of(url: Id) -> String {
    if url.is_null() { String::new() } else { string(send(url, "path", &[])).unwrap_or_default() }
}
fn introduce(token: usize, block: &Held, progress: Id) {
    let end = call(block.get(), &[progress as u64]) as Id;
    if !end.is_null() {
        let end = keep_block(end);
        published(|_, s| s.iter_mut().filter(|s| s.token == token).for_each(|s| s.ends.push((progress as usize, end.clone()))));
    }
}
extern "C-unwind" fn p_publish(this: Id, _: Sel) {
    let path = path_of(p_url(this, std::ptr::null()));
    let weak = Weak::new(this);
    let to = published(|p, s| {
        p.push((weak, path.clone()));
        s.iter().filter(|s| s.path == path || std::path::Path::new(&path).parent() == Some(std::path::Path::new(&s.path))).map(|s| (s.token, s.block.clone())).collect::<Vec<_>>()
    });
    to.iter().for_each(|(t, b)| introduce(*t, b, this));
}
extern "C-unwind" fn p_unpublish(this: Id, _: Sel) {
    let ends = published(|p, s| {
        p.retain(|p| p.0.get() != this);
        s.iter_mut().flat_map(|s| s.ends.extract_if(.., |e| e.0 == this as usize)).collect::<Vec<_>>()
    });
    for e in &ends {
        call(e.1.get(), &[]);
    }
}
extern "C-unwind" fn p_subscribe(_: Id, _: Sel, url: Id, block: Id) -> Id {
    let token = objc_autorelease(obuntu_abi_objc::runtime::objc_alloc_init(crate::payload::get_class("NSObject")));
    let (path, block) = (path_of(url), keep_block(block));
    let there = published(|p, s| {
        s.push(Subscriber { token: objc_retain(token) as usize, path: path.clone(), block: block.clone(), ends: Vec::new() });
        p.iter().filter(|p| p.1 == path || std::path::Path::new(&p.1).parent() == Some(std::path::Path::new(&path))).map(|p| Held::new(p.0.get())).collect::<Vec<_>>()
    });
    there.iter().filter(|p| !p.get().is_null()).for_each(|p| introduce(token as usize, &block, p.get()));
    token
}
extern "C-unwind" fn p_unsubscribe(_: Id, _: Sel, token: Id) {
    let gone = published(|_, s| s.extract_if(.., |s| s.token == token as usize).collect::<Vec<_>>());
    if !gone.is_empty() {
        obuntu_abi_objc::runtime::objc_release(token);
    }
}

pub fn register() {
    let c = define::<Progress>("NSProgress", "NSObject");
    class_methods(c, &[
        ("currentProgress", p_current as P),
        ("progressWithTotalUnitCount:", p_make as P),
        ("discreteProgressWithTotalUnitCount:", p_make_discrete as P),
        ("progressWithTotalUnitCount:parent:pendingUnitCount:", p_make_part as P),
        ("addSubscriberForFileURL:withPublishingHandler:", p_subscribe as P),
        ("removeSubscriber:", p_unsubscribe as P),
    ]);
    methods(c, &[
        ("init", p_init as P),
        ("initWithParent:userInfo:", p_init_whole as P),
        ("addChild:withPendingUnitCount:", p_add as P),
        ("becomeCurrentWithPendingUnitCount:", p_become as P),
        ("resignCurrent", p_resign as P),
        ("performAsCurrentWithPendingUnitCount:usingBlock:", p_perform as P),
        ("totalUnitCount", p_total as P),
        ("setTotalUnitCount:", p_set_total as P),
        ("completedUnitCount", p_done as P),
        ("setCompletedUnitCount:", p_set_done as P),
        ("fractionCompleted", p_fraction as P),
        ("isFinished", p_finished as P),
        ("isIndeterminate", p_indeterminate as P),
        ("cancel", p_cancel as P),
        ("pause", p_pause as P),
        ("resume", p_resume as P),
        ("isCancelled", p_cancelled as P),
        ("isPaused", p_paused as P),
        ("isCancellable", p_cancellable as P),
        ("setCancellable:", p_set_cancellable as P),
        ("isPausable", p_pausable as P),
        ("setPausable:", p_set_pausable as P),
        ("cancellationHandler", p_on_cancel as P),
        ("setCancellationHandler:", p_set_on_cancel as P),
        ("pausingHandler", p_on_pause as P),
        ("setPausingHandler:", p_set_on_pause as P),
        ("resumingHandler", p_on_resume as P),
        ("setResumingHandler:", p_set_on_resume as P),
        ("localizedDescription", p_description as P),
        ("setLocalizedDescription:", p_set_description as P),
        ("localizedAdditionalDescription", p_more as P),
        ("setLocalizedAdditionalDescription:", p_set_more as P),
        ("userInfo", p_info as P),
        ("setUserInfoObject:forKey:", p_set_info as P),
        ("kind", p_kind as P),
        ("setKind:", p_set_kind as P),
        ("fileOperationKind", p_operation as P),
        ("setFileOperationKind:", p_set_operation as P),
        ("fileURL", p_url as P),
        ("setFileURL:", p_set_url as P),
        ("fileTotalCount", p_files as P),
        ("setFileTotalCount:", p_set_files as P),
        ("fileCompletedCount", p_files_done as P),
        ("setFileCompletedCount:", p_set_files_done as P),
        ("estimatedTimeRemaining", p_left as P),
        ("setEstimatedTimeRemaining:", p_set_left as P),
        ("throughput", p_speed as P),
        ("setThroughput:", p_set_speed as P),
        ("publish", p_publish as P),
        ("unpublish", p_unpublish as P),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fraction_of(p: Id) -> f64 {
        super::fraction(p)
    }

    #[test]
    fn parts_add_up_to_the_whole() {
        crate::init_foundation_classes();
        let make = |n: usize| send(class("NSProgress"), "progressWithTotalUnitCount:", &[n]);
        let whole = make(10);
        send(whole, "becomeCurrentWithPendingUnitCount:", &[6]);
        let part = make(4);
        let second = make(4);
        send(whole, "resignCurrent", &[]);
        send(part, "setCompletedUnitCount:", &[2]);
        assert_eq!(fraction_of(whole), 0.3);
        send(second, "setCompletedUnitCount:", &[4]);
        assert_eq!(fraction_of(whole), 0.3, "only the first made is the part");
        assert_eq!(string(send(whole, "localizedDescription", &[])).unwrap(), "30% completed");
        send(part, "setCompletedUnitCount:", &[4]);
        assert_eq!((counts(whole), fraction_of(whole)), ((6, 10), 0.6));
        send(whole, "becomeCurrentWithPendingUnitCount:", &[4]);
        send(whole, "resignCurrent", &[]);
        assert!(asks(whole, "isFinished", &[]));

        let (a, b) = (make(1), make(1));
        send(a, "addChild:withPendingUnitCount:", &[b as usize, 1]);
        send(a, "cancel", &[]);
        assert!(asks(b, "isCancelled", &[]) && asks(b, "isIndeterminate", &[]) == false);
        assert!(asks(make(-1i64 as usize), "isIndeterminate", &[]));
    }
}
