//! `FSEvents`: word of what changes in folders and everything below them, over the kernel's
//! own watches (inotify).

use crate::cf::*;
use crate::cf_fd::PollFd;
use crate::cf_extra::{cf_string_to_rust, new_cf_string_from_str, K_CF_TYPE_ARRAY_CALLBACKS, K_CF_TYPE_DICT_KEY_CALLBACKS, K_CF_TYPE_DICT_VALUE_CALLBACKS};
use crate::guest_call::call_c;
use crate::sysctl::cf_release;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CString, OsStr};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

// How a stream is made.
const CF_TYPES: u32 = 1;
const NO_DEFER: u32 = 2;
const WATCH_ROOT: u32 = 4;
const FILE_EVENTS: u32 = 0x10;
const EXTENDED: u32 = 0x40;
// What an event says.
const MUST_SCAN: u32 = 1;
const KERNEL_DROPPED: u32 = 4;
const HISTORY_DONE: u32 = 0x10;
const ROOT_CHANGED: u32 = 0x20;
const CREATED: u32 = 0x100;
const REMOVED: u32 = 0x200;
const METADATA: u32 = 0x400;
const RENAMED: u32 = 0x800;
const MODIFIED: u32 = 0x1000;
const IS_FILE: u32 = 0x1_0000;
const IS_FOLDER: u32 = 0x2_0000;
const IS_LINK: u32 = 0x4_0000;
const SINCE_NOW: u64 = u64::MAX;

extern "C" {
    fn inotify_init1(flags: c_int) -> c_int;
    fn inotify_add_watch(fd: c_int, path: *const c_char, mask: u32) -> c_int;
    fn eventfd(start: u32, flags: c_int) -> c_int;
    fn poll(fds: *mut PollFd, n: usize, ms: c_int) -> c_int;
    fn read(fd: c_int, to: *mut c_void, n: usize) -> isize;
    fn write(fd: c_int, from: *const c_void, n: usize) -> isize;
    fn close(fd: c_int) -> c_int;
}

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
/// Numbers that only grow, from one run of a program to the next too.
fn next_id() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_micros() as u64);
    LAST.try_update(Ordering::AcqRel, Ordering::Acquire, |l| Some(now.max(l + 1))).map_or(now, |l| now.max(l + 1))
}

#[derive(Clone, Debug, PartialEq)]
struct Event {
    path: PathBuf,
    flags: u32,
    id: u64,
    inode: u64,
}
const MAGIC: u64 = 0x4f42_4653_4556_5431;
struct Stream {
    magic: u64,
    callback: usize,
    info: usize,
    drop_info: usize,
    asked: Vec<PathBuf>,
    since: u64,
    latency: Duration,
    flags: u32,
    run_loop: Mutex<Vec<crate::runloop::Attached>>,
    queue: AtomicUsize,
    running: AtomicBool,
    over: AtomicBool,
    wake: AtomicI32,
    waiting: Mutex<Vec<Event>>,
    delivered: Condvar,
    latest: AtomicU64,
}
impl Drop for Stream {
    fn drop(&mut self) {
        if self.drop_info != 0 {
            call_c(self.drop_info, &[self.info as u64]);
        }
    }
}
fn stream<'a>(s: *const c_void) -> Option<&'a Stream> {
    // SAFETY: a stream made below; the mark is there to tell.
    unsafe { s.cast::<Stream>().as_ref() }.filter(|s| s.magic == MAGIC)
}
/// Another hold on a stream, for as long as something is on its way to it.
fn hold(s: *const c_void) -> Arc<Stream> {
    // SAFETY: made by `Arc::into_raw`, and alive as its caller has it.
    unsafe {
        Arc::increment_strong_count(s.cast::<Stream>());
        Arc::from_raw(s.cast::<Stream>())
    }
}

extern "C" fn create(_: *const c_void, callback: *const c_void, context: *const [usize; 5], paths: *const c_void, since: u64, latency: f64, flags: u32) -> *mut c_void {
    let n = cf_array_get_count(paths);
    let asked: Vec<PathBuf> = (0..n).filter_map(|i| cf_string_to_rust(cf_array_get_value_at_index(paths, i))).map(PathBuf::from).collect();
    if callback.is_null() || asked.is_empty() {
        return std::ptr::null_mut();
    }
    // version, info, retain, release, description
    // SAFETY: the caller's, or none.
    let context = unsafe { context.as_ref() }.copied().unwrap_or_default();
    let info = if context[2] != 0 { call_c(context[2], &[context[1] as u64]) as usize } else { context[1] };
    Arc::into_raw(Arc::new(Stream {
        magic: MAGIC,
        callback: callback as usize,
        info,
        drop_info: context[3],
        asked,
        since,
        latency: Duration::from_secs_f64(latency.clamp(0.0, 3600.0)),
        flags,
        run_loop: Mutex::default(),
        queue: AtomicUsize::new(0),
        running: AtomicBool::new(false),
        over: AtomicBool::new(false),
        wake: AtomicI32::new(-1),
        waiting: Mutex::default(),
        delivered: Condvar::new(),
        latest: AtomicU64::new(if since == SINCE_NOW { next_id() } else { since }),
    })) as *mut c_void
}
extern "C" fn schedule(s: *mut c_void, run_loop: *mut c_void, mode: *const c_void) {
    if let Some(s) = stream(s) {
        let new = crate::runloop::attach(run_loop, mode);
        locked(&s.run_loop).push(new);
    }
}
extern "C" fn unschedule(s: *mut c_void, run_loop: *mut c_void, mode: *const c_void) {
    if let Some(s) = stream(s) {
        locked(&s.run_loop).retain(|l| !l.is(run_loop, mode));
    }
}
extern "C" fn set_queue(s: *mut c_void, queue: *mut c_void) {
    if let Some(s) = stream(s) {
        s.queue.store(queue as usize, Ordering::Release);
    }
}

// ---------------------------------------------------------------- Watching

struct Watcher {
    fd: c_int,
    /// Folders by the number of their watch.
    folders: HashMap<c_int, PathBuf>,
    files: bool,
    /// Whether the kernel would not watch any more.
    full: bool,
}
impl Watcher {
    fn new(files: bool) -> Option<Self> {
        const NONBLOCK_CLOEXEC: c_int = 0o2_004_000;
        // SAFETY: gives back a new descriptor.
        let fd = unsafe { inotify_init1(NONBLOCK_CLOEXEC) };
        (fd >= 0).then(|| Self { fd, folders: HashMap::new(), files, full: false })
    }
    fn watch(&mut self, at: &Path) -> bool {
        // modified, attributes, written, moved from and to, created, deleted, itself deleted or moved
        const WHAT: u32 = 0x2 | 0x4 | 0x40 | 0x80 | 0x100 | 0x200 | 0x400 | 0x800;
        const DO_NOT_FOLLOW: u32 = 0x0200_0000;
        const ENOSPC: i32 = 28;
        let Ok(c) = CString::new(at.as_os_str().as_bytes()) else { return false };
        // SAFETY: a path that ends in nothing.
        let w = unsafe { inotify_add_watch(self.fd, c.as_ptr(), WHAT | DO_NOT_FOLLOW) };
        if w < 0 {
            self.full |= std::io::Error::last_os_error().raw_os_error() == Some(ENOSPC);
            return false;
        }
        self.folders.insert(w, at.into());
        true
    }
    /// Watches a folder and those in it, and says what is there when it has just appeared.
    fn add(&mut self, top: &Path, mut found: Option<&mut Vec<Event>>) {
        let mut left = vec![top.to_owned()];
        while let Some(d) = left.pop() {
            if !self.watch(&d) {
                if self.full {
                    return;
                }
                continue;
            }
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let folder = e.file_type().is_ok_and(|t| t.is_dir());
                if let Some(f) = &mut found {
                    f.push(self.event(e.path(), CREATED, folder, &d));
                }
                if folder {
                    left.push(e.path());
                }
            }
        }
    }
    fn event(&self, path: PathBuf, what: u32, folder: bool, parent: &Path) -> Event {
        if !self.files {
            return Event { path: parent.into(), flags: 0, id: next_id(), inode: 0 };
        }
        let m = path.symlink_metadata().ok();
        let kind = match &m {
            Some(m) if m.is_symlink() => IS_LINK,
            _ if folder => IS_FOLDER,
            _ => IS_FILE,
        };
        Event { path, flags: what | kind, id: next_id(), inode: m.map_or(0, |m| m.ino()) }
    }
    fn read(&mut self, roots: &[PathBuf], root_wanted: bool, out: &mut Vec<Event>) {
        #[repr(align(8))]
        struct Room([u8; 65536]);
        let mut b = Box::new(Room([0; 65536]));
        loop {
            // SAFETY: room for that many.
            let n = unsafe { read(self.fd, b.0.as_mut_ptr().cast(), b.0.len()) };
            if n <= 0 {
                return;
            }
            let (mut i, n) = (0, n as usize);
            while i + 16 <= n {
                let w = |o: usize| u32::from_ne_bytes(b.0[i + o..i + o + 4].try_into().unwrap());
                let (watch, mask, len) = (w(0) as i32, w(4), w(12) as usize);
                let name: Vec<u8> = b.0[i + 16..i + 16 + len].iter().copied().take_while(|&c| c != 0).collect();
                i += 16 + len;
                const OVERFLOW: u32 = 0x4000;
                const GONE: u32 = 0x8000;
                const ITSELF: u32 = 0x400 | 0x800;
                const FOLDER: u32 = 0x4000_0000;
                if mask & OVERFLOW != 0 {
                    out.extend(roots.iter().map(|r| Event { path: r.clone(), flags: MUST_SCAN | KERNEL_DROPPED, id: next_id(), inode: 0 }));
                    continue;
                }
                if mask & GONE != 0 {
                    self.folders.remove(&watch);
                    continue;
                }
                let Some(at) = self.folders.get(&watch).cloned() else { continue };
                if mask & ITSELF != 0 {
                    if root_wanted && roots.contains(&at) {
                        out.push(Event { path: at, flags: ROOT_CHANGED, id: 0, inode: 0 });
                    }
                    continue;
                }
                let folder = mask & FOLDER != 0;
                let what = [(0x2, MODIFIED), (0x4, METADATA), (0x40, RENAMED), (0x80, RENAMED), (0x100, CREATED), (0x200, REMOVED)].iter().filter(|m| mask & m.0 != 0).fold(0, |a, m| a | m.1);
                let path = if name.is_empty() { at.clone() } else { at.join(OsStr::from_bytes(&name)) };
                out.push(self.event(path.clone(), what, folder, &at));
                if folder && what & RENAMED != 0 && mask & 0x40 != 0 {
                    // It and those in it have other names now, which are watched anew if they
                    // are still in here.
                    self.folders.retain(|_, p| !p.starts_with(&path));
                }
                if folder && mask & (0x80 | 0x100) != 0 {
                    let mut found = Vec::new();
                    self.add(&path, Some(&mut found));
                    // What came with a renamed folder did not change.
                    if mask & 0x100 != 0 {
                        out.extend(found);
                    }
                }
            }
        }
    }
}
impl Drop for Watcher {
    fn drop(&mut self) {
        // SAFETY: ours.
        unsafe { close(self.fd) };
    }
}
/// The same item's events become one, in the order they last came.
fn merged(all: &mut Vec<Event>) {
    let mut at: HashMap<PathBuf, Event> = HashMap::new();
    for e in all.drain(..) {
        at.entry(e.path.clone())
            .and_modify(|o| {
                o.flags |= e.flags;
                o.id = o.id.max(e.id);
                o.inode = if e.inode != 0 { e.inode } else { o.inode };
            })
            .or_insert(e);
    }
    all.extend(at.into_values());
    all.sort_by_key(|e| e.id);
}
fn real(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.into())
}

extern "C" fn start(p: *mut c_void) -> bool {
    let Some(s) = stream(p) else { return false };
    if s.over.load(Ordering::Acquire) || s.running.swap(true, Ordering::AcqRel) {
        return !s.over.load(Ordering::Acquire);
    }
    let (Some(mut w), wake) = (Watcher::new(s.flags & FILE_EVENTS != 0), unsafe { eventfd(0, 0o2_000_000) }) else { return false };
    s.wake.store(wake, Ordering::Release);
    let s = hold(p);
    let roots: Vec<PathBuf> = s.asked.iter().map(|p| real(p)).collect();
    // Watched before this returns, so that what is changed next is seen; the rest, which can
    // be much, at leisure.
    for r in &roots {
        w.watch(r);
    }
    std::thread::Builder::new()
        .name("fs-events".into())
        .spawn(move || {
            let mut ready = Vec::new();
            if s.since != SINCE_NOW {
                // No record is kept of what changed before, so all may have.
                ready.extend(roots.iter().map(|r| Event { path: r.clone(), flags: MUST_SCAN, id: next_id(), inode: 0 }));
                ready.push(Event { path: roots[0].clone(), flags: HISTORY_DONE, id: next_id(), inode: 0 });
            }
            for r in &roots {
                w.add(r, None);
            }
            if w.full {
                eprintln!("[obuntu-mac-aot] There are too many folders to watch them all for changes (fs.inotify.max_user_watches).");
            }
            let mut first: Option<Instant> = None;
            let mut quiet_since = Instant::now() - s.latency;
            loop {
                if !ready.is_empty() && first.is_none() {
                    first = Some(Instant::now());
                }
                let due = first.map(|f| if s.flags & NO_DEFER != 0 { quiet_since.max(f - s.latency) + s.latency } else { f + s.latency });
                if due.is_some_and(|d| d <= Instant::now()) {
                    merged(&mut ready);
                    locked(&s.waiting).append(&mut ready);
                    ring(&s);
                    (first, quiet_since) = (None, Instant::now());
                }
                let ms = due.filter(|_| first.is_some()).map_or(-1, |d| d.saturating_duration_since(Instant::now()).as_millis() as i32 + 1);
                const POLLIN: i16 = 1;
                let mut fds = [w.fd, wake].map(|fd| PollFd { fd, events: POLLIN, revents: 0 });
                // SAFETY: two descriptors, each with what it is asked for.
                unsafe { poll(fds.as_mut_ptr(), 2, ms) };
                if !s.running.load(Ordering::Acquire) {
                    break;
                }
                w.read(&roots, s.flags & WATCH_ROOT != 0, &mut ready);
            }
            // SAFETY: ours, and nobody else's once the stream is stopped.
            unsafe { close(wake) };
        })
        .is_ok()
}
/// Has what waits delivered where the stream was told to.
fn ring(s: &Arc<Stream>) {
    let to = Arc::into_raw(s.clone()) as *mut c_void;
    match (s.queue.load(Ordering::Acquire), locked(&s.run_loop).first()) {
        (0, None) => drop(unsafe { Arc::from_raw(to.cast::<Stream>()) }),
        (0, Some(l)) => l.call(to, deliver as *const () as usize),
        (q, _) => crate::queues::dispatch_async_f(q as *mut c_void, to, deliver),
    }
}
extern "C" fn deliver(s: *mut c_void) {
    // SAFETY: the hold `ring` gave away.
    let s = unsafe { Arc::from_raw(s.cast::<Stream>()) };
    tell(&s);
}
fn tell(s: &Arc<Stream>) {
    let events = std::mem::take(&mut *locked(&s.waiting));
    if events.is_empty() || !s.running.load(Ordering::Acquire) {
        s.delivered.notify_all();
        return;
    }
    let flags: Vec<u32> = events.iter().map(|e| e.flags).collect();
    let ids: Vec<u64> = events.iter().map(|e| e.id).collect();
    if let Some(&l) = ids.iter().max() {
        s.latest.fetch_max(l, Ordering::AcqRel);
    }
    // A folder is written with a slash at its end when only folders are told of.
    let path = |e: &Event| {
        let mut p = e.path.clone().into_os_string().into_vec();
        if s.flags & FILE_EVENTS == 0 && !p.ends_with(b"/") {
            p.push(b'/');
        }
        p
    };
    let me = Arc::as_ptr(s) as u64;
    let call = |paths: *const c_void| {
        call_c(s.callback, &[me, s.info as u64, events.len() as u64, paths as u64, flags.as_ptr() as u64, ids.as_ptr() as u64]);
    };
    if s.flags & (CF_TYPES | EXTENDED) != 0 {
        let a = cf_array_create_mutable(std::ptr::null(), 0, (&raw const K_CF_TYPE_ARRAY_CALLBACKS).cast());
        for e in &events {
            let mut v = new_cf_string_from_str(&String::from_utf8_lossy(&path(e)));
            if s.flags & EXTENDED != 0 {
                let d = cf_dict_create_mutable(std::ptr::null(), 0, (&raw const K_CF_TYPE_DICT_KEY_CALLBACKS).cast(), (&raw const K_CF_TYPE_DICT_VALUE_CALLBACKS).cast());
                let inode = cf_number_create(std::ptr::null(), 4, (&raw const e.inode).cast());
                for (k, v) in [("path", v), ("fileID", inode)] {
                    let k = new_cf_string_from_str(k);
                    cf_dict_set_value(d, k, v);
                    cf_release(k);
                    cf_release(v);
                }
                v = d;
            }
            cf_array_append_value(a, v);
            cf_release(v);
        }
        call(a);
        cf_release(a);
    } else {
        let all: Vec<CString> = events.iter().map(|e| CString::new(path(e)).unwrap_or_default()).collect();
        let list: Vec<*const c_char> = all.iter().map(|c| c.as_ptr()).collect();
        call(list.as_ptr().cast());
    }
    s.delivered.notify_all();
}
extern "C" fn flush(p: *mut c_void) {
    let Some(s) = stream(p) else { return };
    if !s.running.load(Ordering::Acquire) {
        return;
    }
    // On its own run loop nothing else could deliver it.
    let here = crate::runloop::cf_runloop_get_current();
    let is_here = locked(&s.run_loop).iter().any(|l| l.is_on(here));
    if s.queue.load(Ordering::Acquire) == 0 && is_here {
        tell(&hold(p));
        return;
    }
    let waiting = locked(&s.waiting);
    if !waiting.is_empty() {
        const LONG_ENOUGH: Duration = Duration::from_secs(2);
        let _ = s.delivered.wait_timeout_while(waiting, LONG_ENOUGH, |w| !w.is_empty());
    }
}
extern "C" fn flush_async(p: *mut c_void) -> u64 {
    stream(p).map_or(0, |s| {
        if !locked(&s.waiting).is_empty() {
            ring(&hold(p));
        }
        s.latest.load(Ordering::Acquire)
    })
}
extern "C" fn stop(p: *mut c_void) {
    let Some(s) = stream(p) else { return };
    if s.running.swap(false, Ordering::AcqRel) {
        let one = 1u64;
        // SAFETY: the watcher closes it only after this wakes it.
        unsafe { write(s.wake.swap(-1, Ordering::AcqRel), (&raw const one).cast(), 8) };
    }
}
extern "C" fn invalidate(p: *mut c_void) {
    stop(p);
    if let Some(s) = stream(p) {
        s.over.store(true, Ordering::Release);
        locked(&s.run_loop).clear();
        s.queue.store(0, Ordering::Release);
    }
}
extern "C" fn retain(p: *mut c_void) {
    if stream(p).is_some() {
        std::mem::forget(hold(p));
    }
}
extern "C" fn release(p: *mut c_void) {
    if stream(p).is_some() {
        // SAFETY: the caller's hold.
        drop(unsafe { Arc::from_raw(p.cast::<Stream>()) });
    }
}
extern "C" fn latest(p: *const c_void) -> u64 {
    stream(p).map_or(0, |s| s.latest.load(Ordering::Acquire))
}
extern "C" fn current() -> u64 {
    next_id()
}
extern "C" fn copy_paths(p: *const c_void) -> *mut c_void {
    let a = cf_array_create_mutable(std::ptr::null(), 0, (&raw const K_CF_TYPE_ARRAY_CALLBACKS).cast());
    for p in stream(p).map_or(&[][..], |s| &s.asked) {
        let v = new_cf_string_from_str(&p.to_string_lossy());
        cf_array_append_value(a, v);
        cf_release(v);
    }
    a
}
/// What a number is worth changes when a disk's record is begun again, which this names.
/// There is none here: earlier changes are not known.
extern "C" fn record_of(_device: i32) -> *mut c_void {
    std::ptr::null_mut()
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    type P = *const c_void;
    let all: [(&'static str, P); 15] = [
        ("_FSEventStreamCreate", create as P),
        ("_FSEventStreamScheduleWithRunLoop", schedule as P),
        ("_FSEventStreamUnscheduleFromRunLoop", unschedule as P),
        ("_FSEventStreamSetDispatchQueue", set_queue as P),
        ("_FSEventStreamStart", start as P),
        ("_FSEventStreamStop", stop as P),
        ("_FSEventStreamInvalidate", invalidate as P),
        ("_FSEventStreamRetain", retain as P),
        ("_FSEventStreamRelease", release as P),
        ("_FSEventStreamFlushSync", flush as P),
        ("_FSEventStreamFlushAsync", flush_async as P),
        ("_FSEventStreamGetLatestEventId", latest as P),
        ("_FSEventStreamCopyPathsBeingWatched", copy_paths as P),
        ("_FSEventsGetCurrentEventId", current as P),
        ("_FSEventsCopyUUIDForDevice", record_of as P),
    ];
    syms.extend(all.map(|(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    static SEEN: Mutex<Vec<(PathBuf, u32)>> = Mutex::new(Vec::new());
    extern "C" fn heard(_: *const c_void, info: usize, n: usize, paths: *const *const c_char, flags: *const u32, ids: *const u64) {
        assert_eq!(info, 7);
        for i in 0..n {
            unsafe {
                assert!(*ids.add(i) > 0);
                let p = std::ffi::CStr::from_ptr(*paths.add(i)).to_str().unwrap();
                locked(&SEEN).push((p.into(), *flags.add(i)));
            }
        }
    }
    #[test]
    fn changes_below_a_folder_are_told() {
        let top = std::env::temp_dir().join(format!("oc-fsevents-{}", std::process::id()));
        std::fs::create_dir_all(top.join("a")).unwrap();
        let top = top.canonicalize().unwrap();
        let paths = cf_array_create_mutable(std::ptr::null(), 0, (&raw const K_CF_TYPE_ARRAY_CALLBACKS).cast());
        cf_array_append_value(paths, new_cf_string_from_str(top.to_str().unwrap()));
        let s = create(std::ptr::null(), heard as *const c_void, &[0, 7, 0, 0, 0], paths, SINCE_NOW, 0.05, FILE_EVENTS);
        set_queue(s, crate::queues::dispatch_get_global_queue(0, 0));
        assert!(start(s));
        std::thread::sleep(Duration::from_millis(100));
        std::fs::write(top.join("a/one"), "x").unwrap();
        std::fs::create_dir(top.join("b")).unwrap();
        std::fs::write(top.join("b/two"), "x").unwrap();
        std::fs::rename(top.join("a/one"), top.join("a/three")).unwrap();
        let has = |p: &str, f: u32| locked(&SEEN).iter().any(|(q, g)| *q == top.join(p) && g & f == f);
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until && !(has("a/three", RENAMED) && has("b/two", CREATED | IS_FILE)) {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(has("a/one", CREATED | IS_FILE), "{:?}", locked(&SEEN));
        assert!(has("a/three", RENAMED) && has("b", CREATED | IS_FOLDER) && has("b/two", CREATED | IS_FILE), "{:?}", locked(&SEEN));
        invalidate(s);
        release(s);
        std::fs::remove_dir_all(&top).unwrap();
    }
}
