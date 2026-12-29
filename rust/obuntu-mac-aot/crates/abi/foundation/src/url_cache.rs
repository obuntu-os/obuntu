//! `NSURLCache` and `NSCachedURLResponse`: answers kept in memory, the oldest let go first.
//!
//! Nothing is written to disk: the disk capacity is remembered, and its use is always none.

use crate::support::*;
use crate::values::nsdata_to_vec;
use std::sync::Mutex;

#[derive(Default)]
struct Cached {
    response: Held,
    data: Held,
    info: Held,
    policy: usize,
}
const NOT_ALLOWED: usize = 2;
fn cached<R>(o: Id, f: impl FnOnce(&mut Cached) -> R) -> R {
    with::<Cached, _>(o, f)
}
extern "C-unwind" fn cr_init_all(this: Id, _: Sel, response: Id, data: Id, info: Id, policy: usize) -> Id {
    let new = Cached { response: Held::new(response), data: Held::new(objc_autorelease(send(data, "copy", &[]))), info: Held::new(info), policy };
    let _old = cached(this, |c| std::mem::replace(c, new));
    this
}
extern "C-unwind" fn cr_init(this: Id, s: Sel, response: Id, data: Id) -> Id {
    cr_init_all(this, s, response, data, NIL, 0)
}
extern "C-unwind" fn cr_response(this: Id, _: Sel) -> Id {
    cached(this, |c| c.response.clone()).get()
}
extern "C-unwind" fn cr_data(this: Id, _: Sel) -> Id {
    cached(this, |c| c.data.clone()).get()
}
extern "C-unwind" fn cr_info(this: Id, _: Sel) -> Id {
    cached(this, |c| c.info.clone()).get()
}
extern "C-unwind" fn cr_policy(this: Id, _: Sel) -> usize {
    cached(this, |c| c.policy)
}

struct Entry {
    key: String,
    value: Held,
    size: usize,
    stored: f64,
}
struct Cache {
    /// Oldest use first.
    entries: Vec<Entry>,
    memory: usize,
    disk: usize,
}
impl Default for Cache {
    fn default() -> Cache {
        Cache { entries: Vec::new(), memory: 512_000, disk: 10_000_000 }
    }
}
impl Cache {
    fn used(&self) -> usize {
        self.entries.iter().map(|e| e.size).sum()
    }
    /// Lets the oldest go until the rest fits; they are given back to drop outside the lock.
    fn fit(&mut self) -> Vec<Entry> {
        let mut out = Vec::new();
        while self.used() > self.memory {
            out.push(self.entries.remove(0));
        }
        out
    }
}
fn cache<R>(o: Id, f: impl FnOnce(&mut Cache) -> R) -> R {
    with::<Cache, _>(o, f)
}
fn key(request: Id) -> String {
    let method = string(send(request, "HTTPMethod", &[])).unwrap_or("GET".into());
    let url = string(send(send(request, "URL", &[]), "absoluteString", &[])).unwrap_or_default();
    format!("{method} {}", url.split('#').next().unwrap_or(""))
}
fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

static SHARED: Mutex<usize> = Mutex::new(0);
extern "C-unwind" fn uc_shared(class: Id, _: Sel) -> Id {
    let mut s = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    if *s == 0 {
        *s = objc_retain(make(class, Cache::default())) as usize;
    }
    *s as Id
}
extern "C-unwind" fn uc_set_shared(_: Id, _: Sel, new: Id) {
    let new = if new.is_null() { 0 } else { objc_retain(new) as usize };
    let old = std::mem::replace(&mut *SHARED.lock().unwrap_or_else(|e| e.into_inner()), new);
    if old != 0 {
        // Callers may still be using the one they were given.
        objc_autorelease(old as Id);
    }
}
extern "C-unwind" fn uc_init(this: Id, _: Sel, memory: usize, disk: usize, _place: Id) -> Id {
    cache(this, |c| (c.memory, c.disk) = (memory, disk));
    this
}
extern "C-unwind" fn uc_get(this: Id, _: Sel, request: Id) -> Id {
    let k = key(request);
    cache(this, |c| {
        let i = c.entries.iter().position(|e| e.key == k)?;
        let e = c.entries.remove(i);
        let v = e.value.clone();
        c.entries.push(e);
        Some(v)
    })
    .map_or(NIL, |v| objc_autorelease(objc_retain(v.get())))
}
extern "C-unwind" fn uc_store(this: Id, _: Sel, value: Id, request: Id) {
    if value.is_null() || cached(value, |c| c.policy) == NOT_ALLOWED {
        return;
    }
    let size = nsdata_to_vec(cr_data(value, std::ptr::null())).map_or(0, |d| d.len()) + 512;
    let new = Entry { key: key(request), value: Held::new(value), size, stored: now() };
    let _gone = cache(this, |c| {
        // One answer never takes more than a twentieth of the room.
        if size > c.memory / 20 {
            return Vec::new();
        }
        let mut gone: Vec<Entry> = c.entries.extract_if(.., |e| e.key == new.key).collect();
        c.entries.push(new);
        gone.extend(c.fit());
        gone
    });
}
extern "C-unwind" fn uc_store_task(this: Id, s: Sel, value: Id, task: Id) {
    uc_store(this, s, value, send(task, "currentRequest", &[]));
}
extern "C-unwind" fn uc_get_task(this: Id, s: Sel, task: Id, done: Id) {
    call(done, &[uc_get(this, s, send(task, "currentRequest", &[])) as u64]);
}
extern "C-unwind" fn uc_remove(this: Id, _: Sel, request: Id) {
    let k = key(request);
    let _gone: Vec<Entry> = cache(this, |c| c.entries.extract_if(.., |e| e.key == k).collect());
}
extern "C-unwind" fn uc_remove_task(this: Id, s: Sel, task: Id) {
    uc_remove(this, s, send(task, "currentRequest", &[]));
}
extern "C-unwind" fn uc_clear(this: Id, _: Sel) {
    let _gone = cache(this, |c| std::mem::take(&mut c.entries));
}
extern "C-unwind" fn uc_clear_since(this: Id, _: Sel, date: Id) {
    let since = crate::url_date::nsdate_to_unix_secs(date).unwrap_or(0.0);
    let _gone: Vec<Entry> = cache(this, |c| c.entries.extract_if(.., |e| e.stored >= since).collect());
}
extern "C-unwind" fn uc_memory(this: Id, _: Sel) -> usize {
    cache(this, |c| c.memory)
}
extern "C-unwind" fn uc_set_memory(this: Id, _: Sel, n: usize) {
    let _gone = cache(this, |c| {
        c.memory = n;
        c.fit()
    });
}
extern "C-unwind" fn uc_disk(this: Id, _: Sel) -> usize {
    cache(this, |c| c.disk)
}
extern "C-unwind" fn uc_set_disk(this: Id, _: Sel, n: usize) {
    cache(this, |c| c.disk = n);
}
extern "C-unwind" fn uc_memory_used(this: Id, _: Sel) -> usize {
    cache(this, |c| c.used())
}
extern "C-unwind" fn uc_disk_used(_: Id, _: Sel) -> usize {
    0
}

pub fn register() {
    let r = define::<Cached>("NSCachedURLResponse", "NSObject");
    methods(r, &[
        ("initWithResponse:data:", cr_init as P),
        ("initWithResponse:data:userInfo:storagePolicy:", cr_init_all as P),
        ("response", cr_response as P),
        ("data", cr_data as P),
        ("userInfo", cr_info as P),
        ("storagePolicy", cr_policy as P),
        ("copyWithZone:", same as P),
    ]);
    let c = define::<Cache>("NSURLCache", "NSObject");
    class_methods(c, &[("sharedURLCache", uc_shared as P), ("setSharedURLCache:", uc_set_shared as P)]);
    methods(c, &[
        ("init", init::<Cache> as P),
        ("initWithMemoryCapacity:diskCapacity:diskPath:", uc_init as P),
        ("initWithMemoryCapacity:diskCapacity:directoryURL:", uc_init as P),
        ("cachedResponseForRequest:", uc_get as P),
        ("storeCachedResponse:forRequest:", uc_store as P),
        ("storeCachedResponse:forDataTask:", uc_store_task as P),
        ("getCachedResponseForDataTask:completionHandler:", uc_get_task as P),
        ("removeCachedResponseForRequest:", uc_remove as P),
        ("removeCachedResponseForDataTask:", uc_remove_task as P),
        ("removeAllCachedResponses", uc_clear as P),
        ("removeCachedResponsesSinceDate:", uc_clear_since as P),
        ("memoryCapacity", uc_memory as P),
        ("setMemoryCapacity:", uc_set_memory as P),
        ("diskCapacity", uc_disk as P),
        ("setDiskCapacity:", uc_set_disk as P),
        ("currentMemoryUsage", uc_memory_used as P),
        ("currentDiskUsage", uc_disk_used as P),
    ]);
}
