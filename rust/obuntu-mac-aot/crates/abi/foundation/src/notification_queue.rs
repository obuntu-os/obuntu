//! `NSNotificationQueue`: coalescing and deferred notification posting over `NSNotificationCenter`.

use crate::payload::{add_class_method, add_method, define_class, get_class, payload_init_if_null};
use crate::strings::nsstring_to_string;
use crate::support::{send, Held};
use obuntu_abi_objc::runtime::objc_alloc_init;
use std::cell::RefCell;
use std::ffi::{c_char, c_void};
use std::sync::Mutex;

const POST_WHEN_IDLE: usize = 1;
const POST_ASAP: usize = 2;
const POST_NOW: usize = 3;

const COALESCE_ON_NAME: usize = 1;
const COALESCE_ON_SENDER: usize = 2;

struct Entry {
    notification: Held,
    name: Option<String>,
    sender: usize,
    style: usize,
}

#[derive(Default)]
struct QueueData {
    center: Held,
    pending: Vec<Entry>,
}

struct QueuePayload(Mutex<QueueData>);

impl Default for QueuePayload {
    fn default() -> Self {
        Self(Mutex::new(QueueData::default()))
    }
}

thread_local! {
    static DEFAULT_QUEUE: RefCell<usize> = const { RefCell::new(0) };
}

fn data(this: *mut c_void) -> Option<&'static QueuePayload> {
    unsafe { payload_init_if_null::<QueuePayload>(this) }
}

fn default_center() -> *mut c_void {
    send(get_class("NSNotificationCenter") as *mut c_void, "defaultCenter", &[])
}

fn notif_key(note: *mut c_void) -> (Option<String>, usize) {
    if note.is_null() {
        return (None, 0);
    }
    let name = nsstring_to_string(send(note, "name", &[]));
    let sender = send(note, "object", &[]) as usize;
    (name, sender)
}

fn matches_coalesce(entry: &Entry, name: &Option<String>, sender: usize, mask: usize) -> bool {
    if mask == 0 {
        return false;
    }
    let name_ok = (mask & COALESCE_ON_NAME) == 0 || entry.name == *name;
    let sender_ok = (mask & COALESCE_ON_SENDER) == 0 || entry.sender == sender;
    name_ok && sender_ok
}

fn flush_queue(this_addr: usize) {
    let this = this_addr as *mut c_void;
    let Some(p) = data(this) else { return };
    let (center, batch) = {
        let mut q = p.0.lock().unwrap();
        let c = if q.center.get().is_null() { default_center() } else { q.center.get() };
        (Held::new(c), std::mem::take(&mut q.pending))
    };
    for e in batch {
        send(center.get(), "postNotification:", &[e.notification.get() as usize]);
    }
}

extern "C-unwind" fn default_queue(_: *mut c_void, _: *const c_char) -> *mut c_void {
    DEFAULT_QUEUE.with(|cell| {
        let cur = *cell.borrow();
        if cur != 0 {
            return cur as *mut c_void;
        }
        let obj = objc_alloc_init(get_class("NSNotificationQueue"));
        if let Some(p) = data(obj) {
            p.0.lock().unwrap().center = Held::new(default_center());
        }
        *cell.borrow_mut() = obj as usize;
        obj
    })
}

extern "C-unwind" fn init_with_center(this: *mut c_void, _: *const c_char, center: *mut c_void) -> *mut c_void {
    if let Some(p) = data(this) {
        let c = if center.is_null() { default_center() } else { center };
        p.0.lock().unwrap().center = Held::new(c);
    }
    this
}

extern "C-unwind" fn enqueue_full(
    this: *mut c_void,
    _: *const c_char,
    note: *mut c_void,
    style: usize,
    coalesce_mask: usize,
    _modes: *mut c_void,
) {
    if note.is_null() {
        return;
    }
    let Some(p) = data(this) else { return };
    let (name, sender) = notif_key(note);
    if style == POST_NOW {
        let center = {
            let mut q = p.0.lock().unwrap();
            if coalesce_mask != 0 {
                q.pending.retain(|e| !matches_coalesce(e, &name, sender, coalesce_mask));
            }
            let c = if q.center.get().is_null() { default_center() } else { q.center.get() };
            Held::new(c)
        };
        send(center.get(), "postNotification:", &[note as usize]);
        return;
    }
    let should_schedule = {
        let mut q = p.0.lock().unwrap();
        if coalesce_mask != 0 && q.pending.iter().any(|e| matches_coalesce(e, &name, sender, coalesce_mask)) {
            return;
        }
        let was_empty = q.pending.is_empty();
        q.pending.push(Entry {
            notification: Held::new(note),
            name,
            sender,
            style: if style == POST_WHEN_IDLE { POST_WHEN_IDLE } else { POST_ASAP },
        });
        was_empty
    };
    if should_schedule {
        let addr = this as usize;
        obuntu_abi_objc::dispatch::objc_retain(this);
        extern "C" fn deliver(ctx: *mut c_void) {
            flush_queue(ctx as usize);
            obuntu_abi_objc::dispatch::objc_release(ctx);
        }
        let main_q = obuntu_abi_darwin::sync::dispatch_get_main_queue();
        obuntu_abi_darwin::sync::dispatch_async_f(main_q, addr as *mut c_void, deliver);
    }
}

extern "C-unwind" fn enqueue_simple(this: *mut c_void, _: *const c_char, note: *mut c_void, style: usize) {
    enqueue_full(
        this,
        std::ptr::null(),
        note,
        style,
        COALESCE_ON_NAME | COALESCE_ON_SENDER,
        std::ptr::null_mut(),
    );
}

extern "C-unwind" fn dequeue_matching(this: *mut c_void, _: *const c_char, note: *mut c_void, coalesce_mask: usize) {
    let Some(p) = data(this) else { return };
    let (name, sender) = notif_key(note);
    let mut q = p.0.lock().unwrap();
    q.pending.retain(|e| {
        let _ = e.style;
        !matches_coalesce(e, &name, sender, coalesce_mask)
    });
}

pub fn register() {
    let ns_obj = get_class("NSObject");
    let cls = define_class::<QueuePayload>("NSNotificationQueue", ns_obj);
    add_class_method(cls, "defaultQueue", default_queue as *const c_void);
    add_method(cls, "initWithNotificationCenter:", init_with_center as *const c_void);
    add_method(cls, "enqueueNotification:postingStyle:", enqueue_simple as *const c_void);
    add_method(
        cls,
        "enqueueNotification:postingStyle:coalesceMask:forModes:",
        enqueue_full as *const c_void,
    );
    add_method(
        cls,
        "dequeueNotificationsMatching:coalesceMask:",
        dequeue_matching as *const c_void,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::strings::nsstring_from_str;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    #[test]
    fn coalesces_and_posts_now() {
        crate::init_foundation_classes();
        let nc = send(get_class("NSNotificationCenter") as *mut c_void, "new", &[]);
        let q = send(objc_alloc_init(get_class("NSNotificationQueue")), "initWithNotificationCenter:", &[nc as usize]);
        let name = nsstring_from_str("ObuntuQueueTest");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_in = Arc::clone(&hits);
        let blk = obuntu_abi_objc::blocks::host_block(1, move |_| {
            hits_in.fetch_add(1, Ordering::SeqCst);
        });
        let obs = send(nc, "addObserverForName:object:queue:usingBlock:", &[name as usize, 0, 0, blk as usize]);
        let n_cls = get_class("NSNotification") as *mut c_void;
        let n1 = send(n_cls, "notificationWithName:object:", &[name as usize, 0]);
        let n2 = send(n_cls, "notificationWithName:object:", &[name as usize, 0]);
        enqueue_full(q, std::ptr::null(), n1, POST_ASAP, COALESCE_ON_NAME, std::ptr::null_mut());
        enqueue_full(q, std::ptr::null(), n2, POST_ASAP, COALESCE_ON_NAME, std::ptr::null_mut());
        assert_eq!(data(q).unwrap().0.lock().unwrap().pending.len(), 1);
        dequeue_matching(q, std::ptr::null(), n1, COALESCE_ON_NAME);
        assert_eq!(data(q).unwrap().0.lock().unwrap().pending.len(), 0);
        enqueue_full(q, std::ptr::null(), n1, POST_NOW, 0, std::ptr::null_mut());
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        send(nc, "removeObserver:", &[obs as usize]);
        obuntu_abi_objc::blocks::block_release(blk);
    }
}
