//! Coordinated file access across threads and `NSFilePresenter`s: `NSFileCoordinator`,
//! `NSFileAccessIntent`, and `NSFileVersion`.
//!
//! Readers on the same path run together while writers wait for exclusive access; acquiring
//! locks in path order keeps multi-URL and intent-batch coordination deadlock-free, and a
//! thread that already holds a write lock may re-enter on the same path without stalling.

use crate::extras::nserror_new;
use crate::support::*;
use obuntu_abi_objc::blocks::{block_release, host_block};
use obuntu_abi_objc::runtime::objc_release;
use std::collections::{BTreeMap, HashMap};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::ThreadId;

const COCOA_DOMAIN: &str = "NSCocoaErrorDomain";
const USER_CANCELLED: isize = 3072;
const FILE_NO_SUCH: isize = 260;

// `NSFileCoordinatorReadingOptions` / `NSFileCoordinatorWritingOptions`
const READ_WITHOUT_CHANGES: usize = 1 << 0;
const WRITE_FOR_DELETING: usize = 1 << 0;
const WRITE_FOR_MOVING: usize = 1 << 1;

// ---------------------------------------------------------------- Path locks

#[derive(Default)]
struct LockState {
    readers: usize,
    writer: Option<ThreadId>,
    write_depth: usize,
    waiting_writers: usize,
}

struct PathLock {
    state: Mutex<LockState>,
    cv: Condvar,
}

impl PathLock {
    fn new() -> Self {
        Self { state: Mutex::new(LockState::default()), cv: Condvar::new() }
    }
    fn lock_read(&self, cancelled: &AtomicBool) -> bool {
        let me = std::thread::current().id();
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while (s.writer.is_some() && s.writer != Some(me)) || (s.waiting_writers > 0 && s.writer != Some(me)) {
            if cancelled.load(Ordering::Acquire) {
                return false;
            }
            s = self.cv.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        if cancelled.load(Ordering::Acquire) {
            return false;
        }
        s.readers += 1;
        true
    }
    fn unlock_read(&self) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.readers = s.readers.saturating_sub(1);
        if s.readers == 0 {
            self.cv.notify_all();
        }
    }
    fn lock_write(&self, cancelled: &AtomicBool) -> bool {
        let me = std::thread::current().id();
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.writer == Some(me) {
            s.write_depth += 1;
            return true;
        }
        s.waiting_writers += 1;
        while s.writer.is_some() || s.readers > 0 {
            if cancelled.load(Ordering::Acquire) {
                s.waiting_writers = s.waiting_writers.saturating_sub(1);
                self.cv.notify_all();
                return false;
            }
            s = self.cv.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        s.waiting_writers = s.waiting_writers.saturating_sub(1);
        if cancelled.load(Ordering::Acquire) {
            self.cv.notify_all();
            return false;
        }
        s.writer = Some(me);
        s.write_depth = 1;
        true
    }
    fn unlock_write(&self) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.write_depth = s.write_depth.saturating_sub(1);
        if s.write_depth == 0 {
            s.writer = None;
            self.cv.notify_all();
        }
    }
}

fn path_locks() -> &'static Mutex<HashMap<PathBuf, Arc<PathLock>>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<PathLock>>>> = OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn normalize_path(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

fn lock_for(path: &Path) -> Arc<PathLock> {
    let key = normalize_path(path);
    let mut map = path_locks().lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(map.entry(key).or_insert_with(|| Arc::new(PathLock::new())))
}

/// Holds one or more ordered path locks and releases them on drop.
struct AccessGuard(Vec<(Arc<PathLock>, bool)>);

impl Drop for AccessGuard {
    fn drop(&mut self) {
        for (lock, is_write) in self.0.drain(..).rev() {
            if is_write {
                lock.unlock_write();
            } else {
                lock.unlock_read();
            }
        }
    }
}

/// Acquires locks for `(path, is_write)` in sorted path order so multi-URL access cannot
/// deadlock; if the same path is both read and written, a single write lock covers it.
fn acquire_all(reqs: &[(PathBuf, bool)], cancelled: &AtomicBool) -> Option<AccessGuard> {
    let mut merged: BTreeMap<PathBuf, bool> = BTreeMap::new();
    for (p, write) in reqs {
        let k = normalize_path(p);
        merged.entry(k).and_modify(|w| *w |= *write).or_insert(*write);
    }
    let mut guard = AccessGuard(Vec::with_capacity(merged.len()));
    for (path, is_write) in merged {
        let lock = lock_for(&path);
        let ok = if is_write { lock.lock_write(cancelled) } else { lock.lock_read(cancelled) };
        if !ok {
            return None;
        }
        guard.0.push((lock, is_write));
    }
    Some(guard)
}

fn wake_all_locks() {
    let locks: Vec<Arc<PathLock>> = path_locks().lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
    for l in locks {
        let _g = l.state.lock().unwrap_or_else(|e| e.into_inner());
        l.cv.notify_all();
    }
}

// ---------------------------------------------------------------- Presenters

fn presenters() -> &'static Mutex<Vec<Held>> {
    static LIST: OnceLock<Mutex<Vec<Held>>> = OnceLock::new();
    LIST.get_or_init(|| Mutex::new(Vec::new()))
}

fn url_path(url: Id) -> Option<PathBuf> {
    if url.is_null() {
        return None;
    }
    string(send(url, "path", &[])).map(|s| normalize_path(Path::new(&s)))
}

fn paths_overlap(a: &Path, b: &Path) -> bool {
    a == b || a.starts_with(b) || b.starts_with(a)
}

fn matching_presenters(target: &Path, exclude: Id) -> Vec<Held> {
    let all: Vec<Held> = presenters().lock().unwrap_or_else(|e| e.into_inner()).clone();
    all.into_iter()
        .filter(|p| p.get() != exclude)
        .filter(|p| {
            responds(p.get(), "presentedItemURL")
                && url_path(send(p.get(), "presentedItemURL", &[])).is_some_and(|u| paths_overlap(target, &u))
        })
        .collect()
}

/// Runs `work` on a presenter's `presentedItemOperationQueue` when it provides one, or
/// directly on the calling thread otherwise.
fn run_on_presenter_queue(presenter: Id, wait: bool, work: impl FnOnce() + Send + 'static) {
    let queue = if responds(presenter, "presentedItemOperationQueue") {
        send(presenter, "presentedItemOperationQueue", &[])
    } else {
        NIL
    };
    if queue.is_null() {
        work();
        return;
    }
    let done = Arc::new((Mutex::new(false), Condvar::new()));
    let done_bg = Arc::clone(&done);
    let cell = Mutex::new(Some(work));
    let blk = host_block(0, move |_| {
        if let Some(f) = cell.lock().unwrap_or_else(|e| e.into_inner()).take() {
            f();
        }
        let (m, cv) = &*done_bg;
        *m.lock().unwrap_or_else(|e| e.into_inner()) = true;
        cv.notify_all();
    });
    send(queue, "addOperationWithBlock:", &[blk as usize]);
    block_release(blk);
    if wait {
        let (m, cv) = &*done;
        let mut finished = m.lock().unwrap_or_else(|e| e.into_inner());
        while !*finished {
            finished = cv.wait(finished).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// Invokes a presenter method taking a `void (^)(NSError *errorOrNil)` completion handler
/// and waits for the handler to fire, returning any error the presenter reported.
fn ask_presenter(presenter: Id, selector: &'static str) -> Option<Held> {
    if !responds(presenter, selector) {
        return None;
    }
    let result: Arc<(Mutex<Option<Held>>, Condvar)> = Arc::new((Mutex::new(None), Condvar::new()));
    let res_cb = Arc::clone(&result);
    let completion = host_block(1, move |args| {
        let err = Held::new(args[0] as Id);
        let (m, cv) = &*res_cb;
        *m.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
        cv.notify_all();
    });
    let p_held = Held::new(presenter);
    let c_held = Held::owned(completion);
    run_on_presenter_queue(presenter, false, move || {
        send(p_held.get(), selector, &[c_held.get() as usize]);
    });
    let (m, cv) = &*result;
    let mut slot = m.lock().unwrap_or_else(|e| e.into_inner());
    while slot.is_none() {
        slot = cv.wait(slot).unwrap_or_else(|e| e.into_inner());
    }
    slot.take().filter(|h| !h.get().is_null())
}

fn prepare_presenters(reqs: &[(PathBuf, bool, usize)], exclude: Id) -> Option<Held> {
    for (path, is_write, opts) in reqs {
        for p in matching_presenters(path, exclude) {
            if !is_write && (*opts & READ_WITHOUT_CHANGES) == 0 {
                if let Some(err) = ask_presenter(p.get(), "savePresentedItemChangesWithCompletionHandler:") {
                    return Some(err);
                }
            }
            if *is_write && (*opts & WRITE_FOR_DELETING) != 0 {
                if let Some(err) = ask_presenter(p.get(), "accommodatePresentedItemDeletionWithCompletionHandler:") {
                    return Some(err);
                }
            }
        }
    }
    None
}

fn notify_did_change(reqs: &[(PathBuf, bool, usize)], exclude: Id) {
    for (path, is_write, opts) in reqs {
        if !*is_write || (*opts & (WRITE_FOR_DELETING | WRITE_FOR_MOVING)) != 0 {
            continue;
        }
        for p in matching_presenters(path, exclude) {
            if responds(p.get(), "presentedItemDidChange") {
                let p_held = p.clone();
                run_on_presenter_queue(p.get(), false, move || {
                    send(p_held.get(), "presentedItemDidChange", &[]);
                });
            }
        }
    }
}

// ---------------------------------------------------------------- NSFileAccessIntent

#[derive(Default)]
struct Intent {
    url: Held,
    is_writing: bool,
    options: usize,
}

extern "C-unwind" fn intent_reading(cls: Id, _: Sel, url: Id, options: usize) -> Id {
    make(cls, Intent { url: Held::new(url), is_writing: false, options })
}
extern "C-unwind" fn intent_writing(cls: Id, _: Sel, url: Id, options: usize) -> Id {
    make(cls, Intent { url: Held::new(url), is_writing: true, options })
}
extern "C-unwind" fn intent_url(this: Id, _: Sel) -> Id {
    with::<Intent, _>(this, |i| i.url.get())
}

fn update_intent_url(intent: Id, new_url: Id) {
    with::<Intent, _>(intent, |i| i.url = Held::new(new_url));
}

// ---------------------------------------------------------------- NSFileCoordinator

#[derive(Default)]
struct Coordinator {
    presenter: Held,
    purpose: Option<String>,
    cancelled: Arc<AtomicBool>,
    active_intents: Vec<Held>,
}

fn cancelled_error() -> Id {
    objc_autorelease(nserror_new(COCOA_DOMAIN, USER_CANCELLED, "The file coordination operation was cancelled."))
}

fn write_error(out_err: *mut Id, err: Id) {
    if !out_err.is_null() {
        unsafe { *out_err = err };
    }
}

extern "C-unwind" fn fc_add_presenter(_: Id, _: Sel, presenter: Id) {
    if presenter.is_null() {
        return;
    }
    let mut list = presenters().lock().unwrap_or_else(|e| e.into_inner());
    if !list.iter().any(|p| p.get() == presenter) {
        list.push(Held::new(presenter));
    }
}
extern "C-unwind" fn fc_remove_presenter(_: Id, _: Sel, presenter: Id) {
    if presenter.is_null() {
        return;
    }
    presenters().lock().unwrap_or_else(|e| e.into_inner()).retain(|p| p.get() != presenter);
}
extern "C-unwind" fn fc_presenters(_: Id, _: Sel) -> Id {
    let items: Vec<Id> = presenters().lock().unwrap_or_else(|e| e.into_inner()).iter().map(|p| p.get()).collect();
    array(items)
}

extern "C-unwind" fn fc_init_presenter(this: Id, _: Sel, presenter: Id) -> Id {
    with::<Coordinator, _>(this, |c| {
        c.presenter = Held::new(presenter);
    });
    this
}
extern "C-unwind" fn fc_purpose(this: Id, _: Sel) -> Id {
    with::<Coordinator, _>(this, |c| c.purpose.as_deref().map_or(NIL, text))
}
extern "C-unwind" fn fc_set_purpose(this: Id, _: Sel, purpose: Id) {
    with::<Coordinator, _>(this, |c| c.purpose = string(purpose));
}
extern "C-unwind" fn fc_cancel(this: Id, _: Sel) {
    let flag = with::<Coordinator, _>(this, |c| Arc::clone(&c.cancelled));
    flag.store(true, Ordering::Release);
    wake_all_locks();
}

fn coordinator_context(this: Id) -> (Id, Arc<AtomicBool>) {
    with::<Coordinator, _>(this, |c| (c.presenter.get(), Arc::clone(&c.cancelled)))
}

fn run_coordinated(
    this: Id,
    items: &[(Id, bool, usize)],
    out_error: *mut Id,
    run: impl FnOnce(),
) {
    let (exclude, cancelled) = coordinator_context(this);
    if cancelled.load(Ordering::Acquire) {
        write_error(out_error, cancelled_error());
        return;
    }
    let reqs_with_opts: Vec<(PathBuf, bool, usize)> = items
        .iter()
        .filter_map(|&(u, w, o)| url_path(u).map(|p| (p, w, o)))
        .collect();
    let lock_reqs: Vec<(PathBuf, bool)> = reqs_with_opts.iter().map(|(p, w, _)| (p.clone(), *w)).collect();
    let Some(_guard) = acquire_all(&lock_reqs, &cancelled) else {
        write_error(out_error, cancelled_error());
        return;
    };
    if let Some(err) = prepare_presenters(&reqs_with_opts, exclude) {
        write_error(out_error, objc_autorelease(objc_retain(err.get())));
        return;
    }
    run();
    drop(_guard);
    notify_did_change(&reqs_with_opts, exclude);
}

extern "C-unwind" fn fc_coord_read(this: Id, _: Sel, url: Id, options: usize, out_error: *mut Id, accessor: Id) {
    run_coordinated(this, &[(url, false, options)], out_error, || {
        call(accessor, &[url as u64]);
    });
}

extern "C-unwind" fn fc_coord_write(this: Id, _: Sel, url: Id, options: usize, out_error: *mut Id, accessor: Id) {
    run_coordinated(this, &[(url, true, options)], out_error, || {
        call(accessor, &[url as u64]);
    });
}

extern "C-unwind" fn fc_coord_read_write(
    this: Id,
    _: Sel,
    read_url: Id,
    read_opts: usize,
    write_url: Id,
    write_opts: usize,
    out_error: *mut Id,
    accessor: Id,
) {
    run_coordinated(this, &[(read_url, false, read_opts), (write_url, true, write_opts)], out_error, || {
        call(accessor, &[read_url as u64, write_url as u64]);
    });
}

extern "C-unwind" fn fc_coord_write_write(
    this: Id,
    _: Sel,
    url1: Id,
    opts1: usize,
    url2: Id,
    opts2: usize,
    out_error: *mut Id,
    accessor: Id,
) {
    run_coordinated(this, &[(url1, true, opts1), (url2, true, opts2)], out_error, || {
        call(accessor, &[url1 as u64, url2 as u64]);
    });
}

extern "C-unwind" fn fc_prepare_batch(
    this: Id,
    _: Sel,
    read_urls: Id,
    read_opts: usize,
    write_urls: Id,
    write_opts: usize,
    out_error: *mut Id,
    batch_accessor: Id,
) {
    let (exclude, cancelled) = coordinator_context(this);
    if cancelled.load(Ordering::Acquire) {
        write_error(out_error, cancelled_error());
        return;
    }
    let mut reqs_with_opts = Vec::new();
    for u in list(read_urls) {
        if let Some(p) = url_path(u) {
            reqs_with_opts.push((p, false, read_opts));
        }
    }
    for u in list(write_urls) {
        if let Some(p) = url_path(u) {
            reqs_with_opts.push((p, true, write_opts));
        }
    }
    let lock_reqs: Vec<(PathBuf, bool)> = reqs_with_opts.iter().map(|(p, w, _)| (p.clone(), *w)).collect();
    let Some(guard) = acquire_all(&lock_reqs, &cancelled) else {
        write_error(out_error, cancelled_error());
        return;
    };
    if let Some(err) = prepare_presenters(&reqs_with_opts, exclude) {
        write_error(out_error, objc_autorelease(objc_retain(err.get())));
        return;
    }
    let slot = Arc::new(Mutex::new(Some((guard, reqs_with_opts, Held::new(exclude)))));
    let slot_cb = Arc::clone(&slot);
    let done = host_block(0, move |_| {
        if let Some((guard, reqs, excl)) = slot_cb.lock().unwrap_or_else(|e| e.into_inner()).take() {
            drop(guard);
            notify_did_change(&reqs, excl.get());
        }
    });
    call(batch_accessor, &[done as u64]);
    block_release(done);
    // If the batch accessor returned without invoking completionHandler, avoid leaking locks.
    let leftover = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some((guard, reqs, excl)) = leftover {
        drop(guard);
        notify_did_change(&reqs, excl.get());
    }
}

extern "C-unwind" fn fc_coord_intents(this: Id, _: Sel, intents: Id, queue: Id, accessor: Id) {
    let intent_objs: Vec<Held> = list(intents).into_iter().map(Held::new).collect();
    let acc = keep_block(accessor);
    let coord = Held::new(this);
    let run = move || {
        pooled(|| {
            let (exclude, cancelled) = coordinator_context(coord.get());
            if cancelled.load(Ordering::Acquire) {
                call(acc.get(), &[cancelled_error() as u64]);
                return;
            }
            let reqs_with_opts: Vec<(PathBuf, bool, usize)> = intent_objs
                .iter()
                .filter_map(|ih| {
                    let (url, is_writing, options) = with::<Intent, _>(ih.get(), |i| (i.url.get(), i.is_writing, i.options));
                    url_path(url).map(|p| (p, is_writing, options))
                })
                .collect();
            let lock_reqs: Vec<(PathBuf, bool)> = reqs_with_opts.iter().map(|(p, w, _)| (p.clone(), *w)).collect();
            let Some(guard) = acquire_all(&lock_reqs, &cancelled) else {
                call(acc.get(), &[cancelled_error() as u64]);
                return;
            };
            if let Some(err) = prepare_presenters(&reqs_with_opts, exclude) {
                call(acc.get(), &[objc_autorelease(objc_retain(err.get())) as u64]);
                return;
            }
            with::<Coordinator, _>(coord.get(), |c| c.active_intents = intent_objs.clone());
            call(acc.get(), &[0]);
            with::<Coordinator, _>(coord.get(), |c| c.active_intents.clear());
            drop(guard);
            notify_did_change(&reqs_with_opts, exclude);
        });
    };
    if queue.is_null() {
        run();
        return;
    }
    let cell = Mutex::new(Some(run));
    let blk = host_block(0, move |_| {
        if let Some(f) = cell.lock().unwrap_or_else(|e| e.into_inner()).take() {
            f();
        }
    });
    send(queue, "addOperationWithBlock:", &[blk as usize]);
    block_release(blk);
}

fn update_active_intents(this: Id, old_url: Id, new_url: Id) {
    let Some(old_path) = url_path(old_url) else { return };
    let active: Vec<Held> = with::<Coordinator, _>(this, |c| c.active_intents.clone());
    for ih in active {
        let cur = with::<Intent, _>(ih.get(), |i| i.url.get());
        if url_path(cur).as_deref() == Some(old_path.as_path()) {
            update_intent_url(ih.get(), new_url);
        }
    }
}

extern "C-unwind" fn fc_will_move(this: Id, _: Sel, old_url: Id, new_url: Id) {
    update_active_intents(this, old_url, new_url);
}

extern "C-unwind" fn fc_did_move(this: Id, _: Sel, old_url: Id, new_url: Id) {
    update_active_intents(this, old_url, new_url);
    let Some(old_path) = url_path(old_url) else { return };
    let exclude = with::<Coordinator, _>(this, |c| c.presenter.get());
    let new_held = Held::new(new_url);
    for p in matching_presenters(&old_path, exclude) {
        if responds(p.get(), "presentedItemDidMoveToURL:") {
            let p_held = p.clone();
            let u = new_held.clone();
            run_on_presenter_queue(p.get(), false, move || {
                send(p_held.get(), "presentedItemDidMoveToURL:", &[u.get() as usize]);
            });
        }
    }
}

extern "C-unwind" fn fc_did_change_ubiquity(_: Id, _: Sel, _url: Id, _attrs: Id) {}

// ---------------------------------------------------------------- NSFileVersion

#[derive(Default)]
struct Version {
    url: Held,
    resolved: bool,
    discardable: bool,
}

fn version_for_url(cls: Id, url: Id) -> Id {
    let Some(path) = url_path(url) else { return NIL };
    if !path.exists() {
        return NIL;
    }
    make(cls, Version { url: Held::new(url), resolved: true, discardable: false })
}

extern "C-unwind" fn fv_current(cls: Id, _: Sel, url: Id) -> Id {
    version_for_url(cls, url)
}
extern "C-unwind" fn fv_empty_list(_: Id, _: Sel, _url: Id) -> Id {
    array(Vec::new())
}
extern "C-unwind" fn fv_for_id(cls: Id, _: Sel, url: Id, pid: Id) -> Id {
    let cur = version_for_url(cls, url);
    if cur.is_null() {
        return NIL;
    }
    let cur_id = fv_persistent_id(cur, std::ptr::null());
    if !pid.is_null() && asks(cur_id, "isEqual:", &[pid as usize]) { cur } else { NIL }
}
extern "C-unwind" fn fv_temp_dir(_: Id, _: Sel, _url: Id) -> Id {
    let dir = std::env::temp_dir();
    send(class("NSURL"), "fileURLWithPath:isDirectory:", &[text(&dir.to_string_lossy()) as usize, 1])
}
extern "C-unwind" fn fv_add(cls: Id, _: Sel, url: Id, contents: Id, _options: usize, out_error: *mut Id) -> Id {
    let (Some(dst), Some(src)) = (url_path(url), url_path(contents)) else {
        write_error(out_error, objc_autorelease(nserror_new(COCOA_DOMAIN, FILE_NO_SUCH, "Missing file URL.")));
        return NIL;
    };
    if src != dst {
        if let Err(e) = std::fs::copy(&src, &dst) {
            write_error(out_error, objc_autorelease(nserror_new(COCOA_DOMAIN, FILE_NO_SUCH, &e.to_string())));
            return NIL;
        }
    }
    version_for_url(cls, url)
}
extern "C-unwind" fn fv_remove_others(_: Id, _: Sel, _url: Id, _out_error: *mut Id) -> bool {
    true
}
extern "C-unwind" fn fv_url(this: Id, _: Sel) -> Id {
    with::<Version, _>(this, |v| v.url.get())
}
extern "C-unwind" fn fv_localized_name(this: Id, _: Sel) -> Id {
    let url = fv_url(this, std::ptr::null());
    url_path(url)
        .and_then(|p| p.file_name().map(|n| text(&n.to_string_lossy())))
        .unwrap_or(NIL)
}
extern "C-unwind" fn fv_computer_name(_: Id, _: Sel) -> Id {
    send(send(class("NSProcessInfo"), "processInfo", &[]), "hostName", &[])
}
extern "C-unwind" fn fv_mod_date(this: Id, _: Sel) -> Id {
    let url = fv_url(this, std::ptr::null());
    let Some(meta) = url_path(url).and_then(|p| std::fs::metadata(p).ok()) else { return NIL };
    let secs = meta.mtime() as f64 + meta.mtime_nsec() as f64 * 1e-9;
    objc_autorelease(crate::url_date::nsdate_from_unix_secs(secs))
}
extern "C-unwind" fn fv_persistent_id(this: Id, _: Sel) -> Id {
    let url = fv_url(this, std::ptr::null());
    let Some(path) = url_path(url) else { return NIL };
    let key = match std::fs::metadata(&path) {
        Ok(m) => format!("{}:{}:{}:{}", m.dev(), m.ino(), m.mtime(), m.mtime_nsec()),
        Err(_) => path.to_string_lossy().into_owned(),
    };
    text(&key)
}
extern "C-unwind" fn fv_false(_: Id, _: Sel) -> bool {
    false
}
extern "C-unwind" fn fv_true(_: Id, _: Sel) -> bool {
    true
}
extern "C-unwind" fn fv_is_resolved(this: Id, _: Sel) -> bool {
    with::<Version, _>(this, |v| v.resolved)
}
extern "C-unwind" fn fv_set_resolved(this: Id, _: Sel, v: bool) {
    with::<Version, _>(this, |s| s.resolved = v);
}
extern "C-unwind" fn fv_is_discardable(this: Id, _: Sel) -> bool {
    with::<Version, _>(this, |v| v.discardable)
}
extern "C-unwind" fn fv_set_discardable(this: Id, _: Sel, v: bool) {
    with::<Version, _>(this, |s| s.discardable = v);
}
extern "C-unwind" fn fv_replace(this: Id, _: Sel, target: Id, _options: usize, out_error: *mut Id) -> Id {
    let src_url = fv_url(this, std::ptr::null());
    let (Some(src), Some(dst)) = (url_path(src_url), url_path(target)) else {
        write_error(out_error, objc_autorelease(nserror_new(COCOA_DOMAIN, FILE_NO_SUCH, "Missing file URL.")));
        return NIL;
    };
    if src != dst {
        if let Err(e) = std::fs::copy(&src, &dst) {
            write_error(out_error, objc_autorelease(nserror_new(COCOA_DOMAIN, FILE_NO_SUCH, &e.to_string())));
            return NIL;
        }
    }
    target
}
extern "C-unwind" fn fv_remove(_: Id, _: Sel, _out_error: *mut Id) -> bool {
    true
}

// ---------------------------------------------------------------- Registration

pub fn register() {
    let intent = define::<Intent>("NSFileAccessIntent", "NSObject");
    class_methods(intent, &[
        ("readingIntentWithURL:options:", intent_reading as P),
        ("writingIntentWithURL:options:", intent_writing as P),
    ]);
    methods(intent, &[
        ("init", init::<Intent> as P),
        ("URL", intent_url as P),
    ]);

    let fc = define::<Coordinator>("NSFileCoordinator", "NSObject");
    class_methods(fc, &[
        ("addFilePresenter:", fc_add_presenter as P),
        ("removeFilePresenter:", fc_remove_presenter as P),
        ("filePresenters", fc_presenters as P),
    ]);
    methods(fc, &[
        ("init", init::<Coordinator> as P),
        ("initWithFilePresenter:", fc_init_presenter as P),
        ("purposeIdentifier", fc_purpose as P),
        ("setPurposeIdentifier:", fc_set_purpose as P),
        ("cancel", fc_cancel as P),
        ("coordinateReadingItemAtURL:options:error:byAccessor:", fc_coord_read as P),
        ("coordinateWritingItemAtURL:options:error:byAccessor:", fc_coord_write as P),
        ("coordinateReadingItemAtURL:options:writingItemAtURL:options:error:byAccessor:", fc_coord_read_write as P),
        ("coordinateWritingItemAtURL:options:writingItemAtURL:options:error:byAccessor:", fc_coord_write_write as P),
        ("prepareForReadingItemsAtURLs:options:writingItemsAtURLs:options:error:byAccessor:", fc_prepare_batch as P),
        ("coordinateAccessWithIntents:queue:byAccessor:", fc_coord_intents as P),
        ("itemAtURL:willMoveToURL:", fc_will_move as P),
        ("itemAtURL:didMoveToURL:", fc_did_move as P),
        ("itemAtURL:didChangeUbiquityAttributes:", fc_did_change_ubiquity as P),
    ]);

    let fv = define::<Version>("NSFileVersion", "NSObject");
    class_methods(fv, &[
        ("currentVersionOfItemAtURL:", fv_current as P),
        ("otherVersionsOfItemAtURL:", fv_empty_list as P),
        ("unresolvedConflictVersionsOfItemAtURL:", fv_empty_list as P),
        ("versionOfItemAtURL:forPersistentIdentifier:", fv_for_id as P),
        ("temporaryDirectoryURLForNewVersionOfItemAtURL:", fv_temp_dir as P),
        ("addVersionOfItemAtURL:withContentsOfURL:options:error:", fv_add as P),
        ("removeOtherVersionsOfItemAtURL:error:", fv_remove_others as P),
    ]);
    methods(fv, &[
        ("init", init::<Version> as P),
        ("URL", fv_url as P),
        ("localizedName", fv_localized_name as P),
        ("localizedNameOfSavingComputer", fv_computer_name as P),
        ("modificationDate", fv_mod_date as P),
        ("persistentIdentifier", fv_persistent_id as P),
        ("isConflict", fv_false as P),
        ("isResolved", fv_is_resolved as P),
        ("setResolved:", fv_set_resolved as P),
        ("isDiscardable", fv_is_discardable as P),
        ("setDiscardable:", fv_set_discardable as P),
        ("hasLocalContents", fv_true as P),
        ("hasThumbnail", fv_false as P),
        ("replaceItemAtURL:options:error:", fv_replace as P),
        ("removeAndReturnError:", fv_remove as P),
    ]);
    let _ = objc_release;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;
    use std::time::Duration;

    fn file_url(p: &Path) -> Id {
        send(class("NSURL"), "fileURLWithPath:", &[text(&p.to_string_lossy()) as usize])
    }

    #[test]
    fn coordinated_write_serializes_with_readers_and_updates_moved_intents() {
        crate::init_foundation_classes();
        let dir = std::env::temp_dir().join(format!("omac-fc-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let a = dir.join("a.txt");
        let b = dir.join("b.txt");
        std::fs::write(&a, b"initial").unwrap();

        let fc = send(send(class("NSFileCoordinator"), "alloc", &[]), "initWithFilePresenter:", &[0]);
        send(fc, "setPurposeIdentifier:", &[text("com.obuntu.test") as usize]);
        assert_eq!(string(send(fc, "purposeIdentifier", &[])).as_deref(), Some("com.obuntu.test"));

        // Re-entrant write + read on the same thread does not deadlock.
        let inner_hits = Arc::new(AtomicUsize::new(0));
        let hits_w = Arc::clone(&inner_hits);
        let fc_held = Held::new(fc);
        let u_a = file_url(&a);
        let write_blk = host_block(1, move |args| {
            let p = url_path(args[0] as Id).unwrap();
            std::fs::write(&p, b"updated").unwrap();
            let hits_r = Arc::clone(&hits_w);
            let read_blk = host_block(1, move |rargs| {
                let data = std::fs::read(url_path(rargs[0] as Id).unwrap()).unwrap();
                assert_eq!(data, b"updated");
                hits_r.fetch_add(1, Ordering::SeqCst);
            });
            let mut err = NIL;
            send(fc_held.get(), "coordinateReadingItemAtURL:options:error:byAccessor:", &[args[0] as usize, 0, &mut err as *mut Id as usize, read_blk as usize]);
            assert!(err.is_null());
            block_release(read_blk);
        });
        let mut err = NIL;
        send(fc, "coordinateWritingItemAtURL:options:error:byAccessor:", &[u_a as usize, 0, &mut err as *mut Id as usize, write_blk as usize]);
        assert!(err.is_null());
        assert_eq!(inner_hits.load(Ordering::SeqCst), 1);
        block_release(write_blk);

        // Intents on an NSOperationQueue update URL on itemAtURL:willMoveToURL:.
        let q = send(class("NSOperationQueue"), "new", &[]);
        let intent = send(class("NSFileAccessIntent"), "writingIntentWithURL:options:", &[u_a as usize, WRITE_FOR_MOVING]);
        let u_b = file_url(&b);
        let (tx, rx) = mpsc::channel();
        let intent_h = Held::new(intent);
        let fc_h2 = Held::new(fc);
        let u_a_h = Held::new(u_a);
        let u_b_h = Held::new(u_b);
        let acc = host_block(1, move |args| {
            assert_eq!(args[0], 0);
            send(fc_h2.get(), "itemAtURL:willMoveToURL:", &[u_a_h.get() as usize, u_b_h.get() as usize]);
            let moved = url_path(send(intent_h.get(), "URL", &[]));
            tx.send(moved).unwrap();
        });
        send(fc, "coordinateAccessWithIntents:queue:byAccessor:", &[array(vec![intent]) as usize, q as usize, acc as usize]);
        let moved = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(moved, Some(normalize_path(&b)));
        block_release(acc);
        objc_release(q);

        // Cancelled coordinator reports NSUserCancelledError (3072) without running accessor.
        send(fc, "cancel", &[]);
        let ran = Arc::new(AtomicUsize::new(0));
        let ran_cb = Arc::clone(&ran);
        let blk = host_block(1, move |_| {
            ran_cb.fetch_add(1, Ordering::SeqCst);
        });
        let mut cerr = NIL;
        send(fc, "coordinateReadingItemAtURL:options:error:byAccessor:", &[u_a as usize, 0, &mut cerr as *mut Id as usize, blk as usize]);
        assert_eq!(ran.load(Ordering::SeqCst), 0);
        assert!(!cerr.is_null());
        assert_eq!(send(cerr, "code", &[]) as isize, USER_CANCELLED);
        block_release(blk);
        objc_release(fc);

        // NSFileVersion sees the existing file and rejects missing ones.
        let v = send(class("NSFileVersion"), "currentVersionOfItemAtURL:", &[u_a as usize]);
        assert!(!v.is_null());
        assert_eq!(string(send(v, "localizedName", &[])).as_deref(), Some("a.txt"));
        assert!(!asks(v, "isConflict", &[]));
        assert!(asks(v, "hasLocalContents", &[]));
        let pid = send(v, "persistentIdentifier", &[]);
        assert!(!send(class("NSFileVersion"), "versionOfItemAtURL:forPersistentIdentifier:", &[u_a as usize, pid as usize]).is_null());
        assert!(send(class("NSFileVersion"), "currentVersionOfItemAtURL:", &[file_url(&dir.join("missing.txt")) as usize]).is_null());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn writer_blocks_until_concurrent_reader_finishes() {
        crate::init_foundation_classes();
        let dir = std::env::temp_dir().join(format!("omac-fc-rw-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("shared.txt");
        std::fs::write(&path, b"v1").unwrap();

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let order = Arc::new(Mutex::new(Vec::<&'static str>::new()));

        let p1 = path.clone();
        let o1 = Arc::clone(&order);
        let release_rx = Mutex::new(release_rx);
        let reader = std::thread::spawn(move || {
            pooled(|| {
                let fc = send(send(class("NSFileCoordinator"), "alloc", &[]), "init", &[]);
                let u = file_url(&p1);
                let blk = host_block(1, move |_| {
                    o1.lock().unwrap().push("read-start");
                    entered_tx.send(()).unwrap();
                    release_rx.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap();
                    o1.lock().unwrap().push("read-end");
                });
                let mut err = NIL;
                send(fc, "coordinateReadingItemAtURL:options:error:byAccessor:", &[u as usize, 0, &mut err as *mut Id as usize, blk as usize]);
                block_release(blk);
                objc_release(fc);
            });
        });

        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let p2 = path.clone();
        let o2 = Arc::clone(&order);
        let writer = std::thread::spawn(move || {
            pooled(|| {
                let fc = send(send(class("NSFileCoordinator"), "alloc", &[]), "init", &[]);
                let u = file_url(&p2);
                let blk = host_block(1, move |_| {
                    o2.lock().unwrap().push("write");
                });
                let mut err = NIL;
                send(fc, "coordinateWritingItemAtURL:options:error:byAccessor:", &[u as usize, 0, &mut err as *mut Id as usize, blk as usize]);
                block_release(blk);
                objc_release(fc);
            });
        });

        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(*order.lock().unwrap(), vec!["read-start"]);
        release_tx.send(()).unwrap();
        reader.join().unwrap();
        writer.join().unwrap();
        assert_eq!(*order.lock().unwrap(), vec!["read-start", "read-end", "write"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
