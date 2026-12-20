//! Foundation runtime services: `NSNotification`, `NSNotificationCenter`, `NSTimer`,
//! `NSRunLoop`, `NSThread`, `NSOperationQueue` (plus `NSURLSession`/`NSKeyedUnarchiver` in `net_archive`).

use crate::payload::{
    add_class_method, add_method, alloc_with_payload, define_class, payload_init_if_null,
    payload_ref, pin_immortal,
};
use crate::strings::{nsstring_from_str, nsstring_to_string};
use obuntu_abi_objc::blocks::{block_copy, block_release, BlockLiteral};
use obuntu_abi_objc::runtime::{
    ns_object_class, objc_alloc_init, objc_msgSend, objc_release, objc_retain, ObjcClass,
};
use obuntu_abi_objc::selector::intern_sel;
use std::ffi::{c_char, c_void, CString};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

static NS_NOTIF_CLS: OnceLock<usize> = OnceLock::new();
static NS_NOTIF_CENTER_CLS: OnceLock<usize> = OnceLock::new();
static NS_TIMER_CLS: OnceLock<usize> = OnceLock::new();
static NS_RUNLOOP_CLS: OnceLock<usize> = OnceLock::new();
static NS_THREAD_CLS: OnceLock<usize> = OnceLock::new();
static NS_OPQUEUE_CLS: OnceLock<usize> = OnceLock::new();

static DEFAULT_CENTER: OnceLock<usize> = OnceLock::new();
static MAIN_RUNLOOP: OnceLock<usize> = OnceLock::new();
static MAIN_THREAD: OnceLock<usize> = OnceLock::new();
static MAIN_OPQUEUE: OnceLock<usize> = OnceLock::new();

struct NotificationData {
    name: String,
    object: usize,
    user_info: usize,
}
impl Drop for NotificationData {
    fn drop(&mut self) {
        if self.object != 0 { objc_release(self.object as *mut c_void); }
        if self.user_info != 0 { objc_release(self.user_info as *mut c_void); }
    }
}

#[derive(Clone)]
struct ObserverEntry {
    observer: usize,
    selector: usize,
    block: usize,
    queue: usize,
    name: Option<String>,
    filter_obj: usize,
}

#[derive(Default)]
struct NotificationCenterData(Mutex<Vec<ObserverEntry>>);

impl Drop for NotificationCenterData {
    fn drop(&mut self) {
        for e in self.0.get_mut().unwrap().drain(..) {
            if e.block != 0 { block_release(e.block as *mut c_void); }
            if e.queue != 0 { objc_release(e.queue as *mut c_void); }
        }
    }
}

fn invoke_notif_block(block: *mut c_void, notif: *mut c_void) {
    if (block as usize) < 0x1000 {
        return;
    }
    let invoke = unsafe { (*(block as *const BlockLiteral)).invoke };
    if (invoke as usize) >= 0x1000 {
        let f: extern "C" fn(*mut c_void, *mut c_void) = unsafe { std::mem::transmute(invoke) };
        f(block, notif);
    }
}

extern "C" fn notif_name(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&unsafe { payload_ref::<NotificationData>(obj) }.map(|n| n.name.clone()).unwrap_or_default())
}
extern "C" fn notif_object(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<NotificationData>(obj) }.map(|n| n.object as *mut c_void).unwrap_or(std::ptr::null_mut())
}
extern "C" fn notif_user_info(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<NotificationData>(obj) }.map(|n| n.user_info as *mut c_void).unwrap_or(std::ptr::null_mut())
}

extern "C" fn nc_default(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    *DEFAULT_CENTER.get_or_init(|| {
        pin_immortal(alloc_with_payload(
            *NS_NOTIF_CENTER_CLS.get().unwrap() as *const ObjcClass,
            NotificationCenterData::default(),
        )) as usize
    }) as *mut c_void
}
extern "C" fn nc_add_observer(center: *mut c_void, _sel: *const c_char, observer: *mut c_void, cb_sel: *const c_char, name: *const c_void, filter_obj: *mut c_void) {
    if observer.is_null() || cb_sel.is_null() { return; }
    let Some(nc) = (unsafe { payload_ref::<NotificationCenterData>(center) }) else { return };
    nc.0.lock().unwrap().push(ObserverEntry {
        observer: observer as usize,
        selector: cb_sel as usize,
        block: 0,
        queue: 0,
        name: nsstring_to_string(name),
        filter_obj: filter_obj as usize,
    });
}
extern "C" fn nc_add_observer_for_name_block(
    center: *mut c_void,
    _sel: *const c_char,
    name: *const c_void,
    filter_obj: *mut c_void,
    queue: *mut c_void,
    block: *mut c_void,
) -> *mut c_void {
    if block.is_null() {
        return std::ptr::null_mut();
    }
    let Some(nc) = (unsafe { payload_ref::<NotificationCenterData>(center) }) else {
        return std::ptr::null_mut();
    };
    let copied = block_copy(block);
    if copied.is_null() {
        return std::ptr::null_mut();
    }
    let token = objc_alloc_init(ns_object_class());
    nc.0.lock().unwrap().push(ObserverEntry {
        observer: token as usize,
        selector: 0,
        block: copied as usize,
        queue: if queue.is_null() { 0 } else { objc_retain(queue) as usize },
        name: nsstring_to_string(name),
        filter_obj: filter_obj as usize,
    });
    token
}
extern "C" fn nc_remove_observer(center: *mut c_void, _sel: *const c_char, observer: *mut c_void) {
    if observer.is_null() { return; }
    let Some(nc) = (unsafe { payload_ref::<NotificationCenterData>(center) }) else { return };
    let mut removed = Vec::new();
    {
        let mut g = nc.0.lock().unwrap();
        let mut i = 0;
        while i < g.len() {
            if g[i].observer == observer as usize {
                removed.push(g.swap_remove(i));
            } else {
                i += 1;
            }
        }
    }
    for e in removed {
        if e.block != 0 { block_release(e.block as *mut c_void); }
        if e.queue != 0 { objc_release(e.queue as *mut c_void); }
    }
}
extern "C" fn nc_remove_observer_filtered(
    center: *mut c_void,
    _sel: *const c_char,
    observer: *mut c_void,
    name: *const c_void,
    filter_obj: *mut c_void,
) {
    if observer.is_null() { return; }
    let Some(nc) = (unsafe { payload_ref::<NotificationCenterData>(center) }) else { return };
    let want_name = nsstring_to_string(name);
    let mut removed = Vec::new();
    {
        let mut g = nc.0.lock().unwrap();
        let mut i = 0;
        while i < g.len() {
            let match_obs = g[i].observer == observer as usize;
            let match_name = want_name.is_none() || g[i].name == want_name;
            let match_obj = filter_obj.is_null() || g[i].filter_obj == filter_obj as usize;
            if match_obs && match_name && match_obj {
                removed.push(g.swap_remove(i));
            } else {
                i += 1;
            }
        }
    }
    for e in removed {
        if e.block != 0 { block_release(e.block as *mut c_void); }
        if e.queue != 0 { objc_release(e.queue as *mut c_void); }
    }
}
fn dispatch_notification(center: *mut c_void, name: &str, sender: *mut c_void, notif: *mut c_void) {
    let Some(nc) = (unsafe { payload_ref::<NotificationCenterData>(center) }) else { return };
    let targets: Vec<(usize, usize, usize, usize)> = nc
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|e| {
            e.name.as_deref().is_none_or(|n| n == name)
                && (e.filter_obj == 0 || e.filter_obj == sender as usize)
        })
        .map(|e| {
            let blk = if e.block != 0 { block_copy(e.block as *const c_void) as usize } else { 0 };
            let q = if e.queue != 0 { objc_retain(e.queue as *mut c_void) as usize } else { 0 };
            (e.observer, e.selector, blk, q)
        })
        .collect();
    for (observer, selector, blk, queue) in targets {
        if blk != 0 {
            if queue != 0 {
                if let Some(q) = unsafe { payload_ref::<OpQueueData>(queue as *const c_void) } {
                    q.op_count.fetch_add(1, Ordering::AcqRel);
                    invoke_notif_block(blk as *mut c_void, notif);
                    q.op_count.fetch_sub(1, Ordering::AcqRel);
                } else {
                    invoke_notif_block(blk as *mut c_void, notif);
                }
                objc_release(queue as *mut c_void);
            } else {
                invoke_notif_block(blk as *mut c_void, notif);
            }
            block_release(blk as *mut c_void);
        } else if selector != 0 {
            objc_msgSend(observer as *mut c_void, selector as *const c_char, notif as usize, 0, 0, 0);
        }
    }
}
extern "C" fn nc_post_notif(center: *mut c_void, _sel: *const c_char, notif: *mut c_void) {
    if notif.is_null() { return; }
    let (name, sender) = unsafe { payload_ref::<NotificationData>(notif) }
        .map(|n| (n.name.clone(), n.object as *mut c_void))
        .unwrap_or_default();
    dispatch_notification(center, &name, sender, notif);
}
extern "C" fn nc_post(center: *mut c_void, _sel: *const c_char, name_obj: *const c_void, sender: *mut c_void, user_info: *mut c_void) {
    let name = nsstring_to_string(name_obj).unwrap_or_default();
    let notif = alloc_with_payload(*NS_NOTIF_CLS.get().unwrap() as *const ObjcClass, NotificationData {
        name: name.clone(),
        object: if sender.is_null() { 0 } else { objc_retain(sender) as usize },
        user_info: if user_info.is_null() { 0 } else { objc_retain(user_info) as usize },
    });
    dispatch_notification(center, &name, sender, notif);
    objc_release(notif);
}
extern "C" fn nc_post_simple(center: *mut c_void, sel: *const c_char, name_obj: *const c_void, sender: *mut c_void) {
    nc_post(center, sel, name_obj, sender, std::ptr::null_mut());
}

// --- NSTimer & NSRunLoop ---

struct TimerData {
    interval: f64,
    target: usize,
    selector: usize,
    block: usize,
    user_info: usize,
    repeats: bool,
    valid: AtomicBool,
}
impl Drop for TimerData {
    fn drop(&mut self) {
        if self.block != 0 { block_release(self.block as *mut c_void); }
        if self.user_info != 0 { objc_release(self.user_info as *mut c_void); }
    }
}

extern "C" fn timer_create(cls: *const ObjcClass, _sel: *const c_char, target: *mut c_void, cb_sel: *const c_char, user_info: *mut c_void, repeats: bool) -> *mut c_void {
    alloc_with_payload(cls, TimerData {
        interval: 0.0,
        target: target as usize,
        selector: cb_sel as usize,
        block: 0,
        user_info: if user_info.is_null() { 0 } else { objc_retain(user_info) as usize },
        repeats,
        valid: AtomicBool::new(true),
    })
}
extern "C" fn timer_create_with_interval(
    cls: *const ObjcClass,
    _sel: *const c_char,
    interval: f64,
    target: *mut c_void,
    cb_sel: *const c_char,
    user_info: *mut c_void,
    repeats: bool,
) -> *mut c_void {
    let eff = if interval != 0.0 { interval } else { obuntu_abi_objc::dispatch::msg_fp_args()[0] };
    alloc_with_payload(cls, TimerData {
        interval: eff,
        target: target as usize,
        selector: cb_sel as usize,
        block: 0,
        user_info: if user_info.is_null() { 0 } else { objc_retain(user_info) as usize },
        repeats,
        valid: AtomicBool::new(true),
    })
}
extern "C" fn timer_scheduled_with_interval(
    cls: *const ObjcClass,
    sel: *const c_char,
    interval: f64,
    target: *mut c_void,
    cb_sel: *const c_char,
    user_info: *mut c_void,
    repeats: bool,
) -> *mut c_void {
    let t = timer_create_with_interval(cls, sel, interval, target, cb_sel, user_info, repeats);
    let rl = rl_current(*NS_RUNLOOP_CLS.get().unwrap() as *const ObjcClass, std::ptr::null());
    rl_add_timer(rl, std::ptr::null(), t, std::ptr::null());
    t
}
extern "C" fn timer_with_interval_block(
    cls: *const ObjcClass,
    _sel: *const c_char,
    interval: f64,
    repeats: bool,
    block: *mut c_void,
) -> *mut c_void {
    let eff = if interval != 0.0 { interval } else { obuntu_abi_objc::dispatch::msg_fp_args()[0] };
    let copied = if block.is_null() { 0 } else { block_copy(block) as usize };
    alloc_with_payload(cls, TimerData {
        interval: eff,
        target: 0,
        selector: 0,
        block: copied,
        user_info: 0,
        repeats,
        valid: AtomicBool::new(true),
    })
}
extern "C" fn timer_scheduled_with_interval_block(
    cls: *const ObjcClass,
    sel: *const c_char,
    interval: f64,
    repeats: bool,
    block: *mut c_void,
) -> *mut c_void {
    let t = timer_with_interval_block(cls, sel, interval, repeats, block);
    let rl = rl_current(*NS_RUNLOOP_CLS.get().unwrap() as *const ObjcClass, std::ptr::null());
    rl_add_timer(rl, std::ptr::null(), t, std::ptr::null());
    t
}
extern "C" fn timer_fire(timer: *mut c_void, _sel: *const c_char) {
    let Some(t) = (unsafe { payload_ref::<TimerData>(timer) }) else { return };
    if !t.valid.load(Ordering::Acquire) { return; }
    if t.block != 0 {
        let blk = block_copy(t.block as *const c_void);
        invoke_notif_block(blk, timer);
        block_release(blk);
    } else if t.target != 0 && t.selector != 0 {
        objc_msgSend(t.target as *mut c_void, t.selector as *const c_char, timer as usize, 0, 0, 0);
    }
    if !t.repeats { t.valid.store(false, Ordering::Release); }
}
extern "C" fn timer_invalidate(timer: *mut c_void, _sel: *const c_char) {
    if let Some(t) = unsafe { payload_ref::<TimerData>(timer) } { t.valid.store(false, Ordering::Release); }
}
extern "C" fn timer_is_valid(timer: *const c_void, _sel: *const c_char) -> bool {
    unsafe { payload_ref::<TimerData>(timer) }.is_some_and(|t| t.valid.load(Ordering::Acquire))
}
extern "C" fn timer_user_info(timer: *const c_void, _sel: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<TimerData>(timer) }.map(|t| t.user_info as *mut c_void).unwrap_or(std::ptr::null_mut())
}
extern "C" fn timer_interval(timer: *const c_void, _sel: *const c_char) -> f64 {
    unsafe { payload_ref::<TimerData>(timer) }.map(|t| t.interval).unwrap_or(0.0)
}

struct RunLoopData {
    timers: Mutex<Vec<usize>>,
    is_main: bool,
}

impl Default for RunLoopData {
    fn default() -> Self {
        Self { timers: Mutex::new(Vec::new()), is_main: false }
    }
}

thread_local! {
    static CURRENT_NS_RUNLOOP: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

extern "C" fn rl_main(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    let _ = obuntu_abi_darwin::runloop::is_main_thread();
    *MAIN_RUNLOOP.get_or_init(|| {
        pin_immortal(alloc_with_payload(
            *NS_RUNLOOP_CLS.get().unwrap() as *const ObjcClass,
            RunLoopData { timers: Mutex::new(Vec::new()), is_main: true },
        )) as usize
    }) as *mut c_void
}
extern "C" fn rl_current(cls: *const ObjcClass, sel: *const c_char) -> *mut c_void {
    if obuntu_abi_darwin::runloop::is_main_thread() {
        return rl_main(cls, sel);
    }
    CURRENT_NS_RUNLOOP.with(|cell| {
        let cur = cell.get();
        if cur != 0 {
            cur as *mut c_void
        } else {
            let ptr = pin_immortal(alloc_with_payload(
                *NS_RUNLOOP_CLS.get().unwrap() as *const ObjcClass,
                RunLoopData { timers: Mutex::new(Vec::new()), is_main: false },
            )) as usize;
            cell.set(ptr);
            ptr as *mut c_void
        }
    })
}
extern "C" fn rl_add_timer(rl: *mut c_void, _sel: *const c_char, timer: *mut c_void, _mode: *const c_void) {
    if !timer.is_null() {
        if let Some(r) = unsafe { payload_ref::<RunLoopData>(rl) } {
            r.timers.lock().unwrap().push(objc_retain(timer) as usize);
        }
    }
}
extern "C" fn rl_get_cf(rl: *mut c_void, _sel: *const c_char) -> *mut c_void {
    if unsafe { payload_ref::<RunLoopData>(rl) }.is_some_and(|r| r.is_main) {
        obuntu_abi_darwin::runloop::cf_runloop_get_main()
    } else {
        obuntu_abi_darwin::runloop::cf_runloop_get_current()
    }
}
extern "C" fn rl_current_mode(_rl: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str("kCFRunLoopDefaultMode")
}
extern "C" fn rl_run_mode(rl: *mut c_void, _sel: *const c_char, mode: *const c_void, limit: *const c_void) -> bool {
    let Some(r) = (unsafe { payload_ref::<RunLoopData>(rl) }) else { return false };
    let timers: Vec<usize> = r.timers.lock().unwrap().drain(..).collect();
    let fired = !timers.is_empty();
    for t in timers {
        timer_fire(t as *mut c_void, std::ptr::null());
        objc_release(t as *mut c_void);
    }
    let secs = if let Some(target_ref) = crate::url_date::nsdate_time_interval_since_ref(limit) {
        let now = obuntu_abi_darwin::runloop::cf_absolute_time_now();
        let delta = target_ref - now;
        if delta.is_finite() { delta.clamp(0.0, 1.0) } else { 1.0 }
    } else {
        0.05
    };
    let rc = obuntu_abi_darwin::runloop::cf_runloop_run_in_mode(mode, secs, true);
    fired || rc == 4 || rc == 3 || rc == 2
}

// --- NSThread & NSOperationQueue ---

struct ThreadData {
    name: Mutex<String>,
    is_main: bool,
    dict: std::sync::OnceLock<usize>,
}

thread_local! {
    static CURRENT_NS_THREAD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

extern "C" fn thread_main(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    *MAIN_THREAD.get_or_init(|| {
        pin_immortal(alloc_with_payload(*NS_THREAD_CLS.get().unwrap() as *const ObjcClass, ThreadData {
            name: Mutex::new("main".into()),
            is_main: true,
            dict: std::sync::OnceLock::new(),
        })) as usize
    }) as *mut c_void
}
extern "C" fn thread_current(cls: *const ObjcClass, sel: *const c_char) -> *mut c_void {
    if obuntu_abi_darwin::runloop::is_main_thread() {
        return thread_main(cls, sel);
    }
    CURRENT_NS_THREAD.with(|cell| {
        let cur = cell.get();
        if cur != 0 {
            cur as *mut c_void
        } else {
            let ptr = pin_immortal(alloc_with_payload(*NS_THREAD_CLS.get().unwrap() as *const ObjcClass, ThreadData {
                name: Mutex::new(String::new()),
                is_main: false,
                dict: std::sync::OnceLock::new(),
            })) as usize;
            cell.set(ptr);
            ptr as *mut c_void
        }
    })
}
extern "C" fn thread_is_multithreaded(_cls: *const ObjcClass, _sel: *const c_char) -> bool { true }
extern "C" fn thread_dict(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    if let Some(t) = unsafe { payload_ref::<ThreadData>(obj) } {
        return *t.dict.get_or_init(|| crate::collections::nsmutabledict_empty() as usize) as *mut c_void;
    }
    crate::collections::nsmutabledict_empty()
}
extern "C" fn thread_detach(_cls: *const ObjcClass, _sel: *const c_char, sel_arg: *const c_char, target: *mut c_void, arg: *mut c_void) {
    let t_addr = target as usize;
    let s_addr = sel_arg as usize;
    let a_addr = arg as usize;
    let _ = std::thread::spawn(move || {
        let _ = obuntu_abi_darwin::gs_tls::ensure_darwin_gs_tls();
        if t_addr > 0x1000 && s_addr > 0x1000 {
            obuntu_abi_objc::runtime::objc_msgSend(t_addr as *mut c_void, s_addr as *const c_char, a_addr, 0, 0, 0);
        }
    });
}
extern "C" fn thread_cls_is_main(_cls: *const ObjcClass, _sel: *const c_char) -> bool {
    obuntu_abi_darwin::runloop::is_main_thread()
}
extern "C" fn thread_is_main(obj: *const c_void, _sel: *const c_char) -> bool {
    unsafe { payload_ref::<ThreadData>(obj) }
        .map(|t| t.is_main)
        .unwrap_or_else(obuntu_abi_darwin::runloop::is_main_thread)
}
extern "C" fn thread_get_name(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    nsstring_from_str(&unsafe { payload_ref::<ThreadData>(obj) }.map(|t| t.name.lock().unwrap().clone()).unwrap_or_default())
}
extern "C" fn thread_set_name(obj: *mut c_void, _sel: *const c_char, name: *const c_void) {
    if let Some(t) = unsafe { payload_ref::<ThreadData>(obj) } { *t.name.lock().unwrap() = nsstring_to_string(name).unwrap_or_default(); }
}
extern "C" fn thread_sleep(_cls: *const ObjcClass, _sel: *const c_char, secs: f64) {
    if secs > 0.0 && secs.is_finite() { std::thread::sleep(Duration::from_secs_f64(secs.min(60.0))); }
}

enum PendingOp {
    Block(usize),    // Box<OpWorkCtx> raw ptr
    Operation(usize), // Box<OpWorkCtx> raw ptr
}

struct OpWorkCtx {
    queue_obj: usize,
    payload_ptr: usize, // copied Apple BlockLiteral* or retained NSOperation*
    is_block: bool,
    generation: usize,
}

struct OpQueueData {
    is_main: bool,
    max_concurrent: AtomicIsize,
    qos: AtomicIsize,
    suspended: AtomicBool,
    op_count: AtomicUsize,
    generation: AtomicUsize,
    name: Mutex<String>,
    underlying_queue: AtomicUsize,
    serial_gcd_queue: Mutex<Option<usize>>,
    pending: Mutex<Vec<PendingOp>>,
    wait_mu: Mutex<()>,
    wait_cv: Condvar,
}

impl Default for OpQueueData {
    fn default() -> Self {
        Self {
            is_main: false,
            max_concurrent: AtomicIsize::new(-1),
            qos: AtomicIsize::new(-1), // NSQualityOfServiceDefault
            suspended: AtomicBool::new(false),
            op_count: AtomicUsize::new(0),
            generation: AtomicUsize::new(0),
            name: Mutex::new(String::new()),
            underlying_queue: AtomicUsize::new(0),
            serial_gcd_queue: Mutex::new(None),
            pending: Mutex::new(Vec::new()),
            wait_mu: Mutex::new(()),
            wait_cv: Condvar::new(),
        }
    }
}

impl Drop for OpQueueData {
    fn drop(&mut self) {
        let uq = self.underlying_queue.swap(0, Ordering::AcqRel);
        if uq != 0 {
            obuntu_abi_darwin::sync::dispatch_release(uq as *mut c_void);
        }
        if let Some(sq) = self.serial_gcd_queue.get_mut().unwrap().take() {
            obuntu_abi_darwin::sync::dispatch_release(sq as *mut c_void);
        }
        for p in self.pending.get_mut().unwrap().drain(..) {
            let raw = match p {
                PendingOp::Block(ptr) | PendingOp::Operation(ptr) => ptr,
            };
            let ctx = unsafe { Box::from_raw(raw as *mut OpWorkCtx) };
            if ctx.is_block {
                block_release(ctx.payload_ptr as *mut c_void);
            } else {
                objc_release(ctx.payload_ptr as *mut c_void);
            }
            if ctx.queue_obj != 0 {
                objc_release(ctx.queue_obj as *mut c_void);
            }
        }
    }
}

thread_local! {
    static CURRENT_OPQUEUE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn invoke_zero_arg_block(block: *mut c_void) {
    if (block as usize) < 0x1000 {
        return;
    }
    let invoke = unsafe { (*(block as *const BlockLiteral)).invoke };
    if (invoke as usize) >= 0x1000 {
        let f: extern "C" fn(*mut c_void) = unsafe { std::mem::transmute(invoke) };
        f(block);
    }
}

fn opq_target_gcd_queue(q: &OpQueueData) -> *mut c_void {
    let uq = q.underlying_queue.load(Ordering::Acquire);
    if uq != 0 {
        return uq as *mut c_void;
    }
    if q.is_main {
        return obuntu_abi_darwin::sync::dispatch_get_main_queue();
    }
    if q.max_concurrent.load(Ordering::Acquire) == 1 {
        let mut guard = q.serial_gcd_queue.lock().unwrap();
        if let Some(sq) = *guard {
            return sq as *mut c_void;
        }
        let label = {
            let n = q.name.lock().unwrap();
            let s = if n.is_empty() { "org.obuntu.NSOperationQueue.serial" } else { n.as_str() };
            CString::new(s).unwrap_or_else(|_| CString::new("NSOperationQueue").unwrap())
        };
        let sq = obuntu_abi_darwin::sync::dispatch_queue_create(label.as_ptr(), std::ptr::null());
        *guard = Some(sq as usize);
        return sq;
    }
    obuntu_abi_darwin::sync::dispatch_get_global_queue(0, 0)
}

extern "C" fn opq_work_trampoline(raw_ctx: *mut c_void) {
    if raw_ctx.is_null() {
        return;
    }
    let _ = obuntu_abi_darwin::gs_tls::ensure_darwin_gs_tls();
    let ctx = unsafe { Box::from_raw(raw_ctx as *mut OpWorkCtx) };
    let queue_ptr = ctx.queue_obj as *mut c_void;

    let should_run = unsafe { payload_ref::<OpQueueData>(queue_ptr) }
        .is_some_and(|q| q.generation.load(Ordering::Acquire) == ctx.generation);

    if should_run {
        let prev = CURRENT_OPQUEUE.with(|c| {
            let old = c.get();
            c.set(ctx.queue_obj);
            old
        });
        if ctx.is_block {
            invoke_zero_arg_block(ctx.payload_ptr as *mut c_void);
        } else if ctx.payload_ptr >= 0x1000 {
            let op = ctx.payload_ptr as *mut c_void;
            let cls = obuntu_abi_objc::runtime::object_getClass(op);
            let start_sel = intern_sel("start");
            let main_sel = intern_sel("main");
            if obuntu_abi_objc::runtime::class_respondsToSelector(cls, start_sel) {
                objc_msgSend(op, start_sel, 0, 0, 0, 0);
            } else if obuntu_abi_objc::runtime::class_respondsToSelector(cls, main_sel) {
                objc_msgSend(op, main_sel, 0, 0, 0, 0);
            }
        }
        CURRENT_OPQUEUE.with(|c| c.set(prev));
    }

    if ctx.is_block {
        block_release(ctx.payload_ptr as *mut c_void);
    } else {
        objc_release(ctx.payload_ptr as *mut c_void);
    }

    if let Some(q) = unsafe { payload_ref::<OpQueueData>(queue_ptr) } {
        let prev_cnt = q.op_count.fetch_sub(1, Ordering::AcqRel);
        if prev_cnt <= 1 {
            let _g = q.wait_mu.lock().unwrap();
            q.wait_cv.notify_all();
        }
    }
    if !queue_ptr.is_null() {
        objc_release(queue_ptr);
    }
}

fn opq_schedule_ctx(queue_obj: *mut c_void, q: &OpQueueData, ctx: Box<OpWorkCtx>) {
    let is_block = ctx.is_block;
    let raw_ctx = Box::into_raw(ctx) as *mut c_void;
    q.op_count.fetch_add(1, Ordering::AcqRel);
    if q.suspended.load(Ordering::Acquire) {
        let mut p = q.pending.lock().unwrap();
        if q.suspended.load(Ordering::Acquire) {
            p.push(if is_block {
                PendingOp::Block(raw_ctx as usize)
            } else {
                PendingOp::Operation(raw_ctx as usize)
            });
            return;
        }
    }
    let _ = queue_obj;
    let target = opq_target_gcd_queue(q);
    obuntu_abi_darwin::sync::dispatch_async_f(target, raw_ctx, opq_work_trampoline);
}

extern "C" fn opq_main(_cls: *const ObjcClass, _sel: *const c_char) -> *mut c_void {
    *MAIN_OPQUEUE.get_or_init(|| {
        let mut data = OpQueueData::default();
        data.is_main = true;
        data.max_concurrent = AtomicIsize::new(1);
        *data.name.get_mut().unwrap() = "NSOperationQueue Main Queue".into();
        pin_immortal(alloc_with_payload(
            *NS_OPQUEUE_CLS.get().unwrap() as *const ObjcClass,
            data,
        )) as usize
    }) as *mut c_void
}
extern "C" fn opq_current(cls: *const ObjcClass, sel: *const c_char) -> *mut c_void {
    let cur = CURRENT_OPQUEUE.with(|c| c.get());
    if cur != 0 {
        return cur as *mut c_void;
    }
    if obuntu_abi_darwin::runloop::is_main_thread() {
        return opq_main(cls, sel);
    }
    std::ptr::null_mut()
}
extern "C" fn opq_init(obj: *mut c_void, _sel: *const c_char) -> *mut c_void {
    let _ = unsafe { payload_init_if_null::<OpQueueData>(obj) };
    obj
}
extern "C" fn opq_add_block(obj: *mut c_void, _sel: *const c_char, block: *mut c_void) {
    if obj.is_null() || (block as usize) < 0x1000 {
        return;
    }
    let Some(q) = (unsafe { payload_init_if_null::<OpQueueData>(obj) }) else { return };
    let copied = block_copy(block);
    if copied.is_null() {
        return;
    }
    let ctx = Box::new(OpWorkCtx {
        queue_obj: objc_retain(obj) as usize,
        payload_ptr: copied as usize,
        is_block: true,
        generation: q.generation.load(Ordering::Acquire),
    });
    opq_schedule_ctx(obj, q, ctx);
}
extern "C" fn opq_add_operation(obj: *mut c_void, _sel: *const c_char, op: *mut c_void) {
    if obj.is_null() || (op as usize) < 0x1000 {
        return;
    }
    let Some(q) = (unsafe { payload_init_if_null::<OpQueueData>(obj) }) else { return };
    let ctx = Box::new(OpWorkCtx {
        queue_obj: objc_retain(obj) as usize,
        payload_ptr: objc_retain(op) as usize,
        is_block: false,
        generation: q.generation.load(Ordering::Acquire),
    });
    opq_schedule_ctx(obj, q, ctx);
}
extern "C" fn opq_add_operations_wait(
    obj: *mut c_void,
    sel: *const c_char,
    ops_arr: *const c_void,
    wait: bool,
) {
    if let Some(items) = crate::collections::nsarray_to_vec(ops_arr) {
        for op in items {
            opq_add_operation(obj, sel, op);
        }
    }
    if wait {
        opq_wait(obj, sel);
    }
}
extern "C" fn opq_max_conc(obj: *const c_void, _sel: *const c_char) -> isize {
    unsafe { payload_ref::<OpQueueData>(obj) }.map(|q| q.max_concurrent.load(Ordering::Acquire)).unwrap_or(-1)
}
extern "C" fn opq_set_max_conc(obj: *mut c_void, _sel: *const c_char, v: isize) {
    if let Some(q) = unsafe { payload_init_if_null::<OpQueueData>(obj) } {
        q.max_concurrent.store(v, Ordering::Release);
    }
}
extern "C" fn opq_qos(obj: *const c_void, _sel: *const c_char) -> isize {
    unsafe { payload_ref::<OpQueueData>(obj) }.map(|q| q.qos.load(Ordering::Acquire)).unwrap_or(-1)
}
extern "C" fn opq_set_qos(obj: *mut c_void, _sel: *const c_char, v: isize) {
    if let Some(q) = unsafe { payload_init_if_null::<OpQueueData>(obj) } {
        q.qos.store(v, Ordering::Release);
    }
}
extern "C" fn opq_is_suspended(obj: *const c_void, _sel: *const c_char) -> bool {
    unsafe { payload_ref::<OpQueueData>(obj) }.is_some_and(|q| q.suspended.load(Ordering::Acquire))
}
extern "C" fn opq_set_suspended(obj: *mut c_void, _sel: *const c_char, suspend: bool) {
    let Some(q) = (unsafe { payload_init_if_null::<OpQueueData>(obj) }) else { return };
    q.suspended.store(suspend, Ordering::Release);
    if !suspend {
        let queued: Vec<PendingOp> = q.pending.lock().unwrap().drain(..).collect();
        if !queued.is_empty() {
            let target = opq_target_gcd_queue(q);
            for item in queued {
                let raw_ctx = match item {
                    PendingOp::Block(ptr) | PendingOp::Operation(ptr) => ptr as *mut c_void,
                };
                obuntu_abi_darwin::sync::dispatch_async_f(target, raw_ctx, opq_work_trampoline);
            }
        }
    }
}
extern "C" fn opq_cancel_all(obj: *mut c_void, _sel: *const c_char) {
    let Some(q) = (unsafe { payload_ref::<OpQueueData>(obj) }) else { return };
    q.generation.fetch_add(1, Ordering::AcqRel);
    let dropped: Vec<PendingOp> = q.pending.lock().unwrap().drain(..).collect();
    let dropped_len = dropped.len();
    for item in dropped {
        let raw = match item {
            PendingOp::Block(ptr) | PendingOp::Operation(ptr) => ptr,
        };
        let ctx = unsafe { Box::from_raw(raw as *mut OpWorkCtx) };
        if ctx.is_block {
            block_release(ctx.payload_ptr as *mut c_void);
        } else {
            objc_release(ctx.payload_ptr as *mut c_void);
        }
        if ctx.queue_obj != 0 {
            objc_release(ctx.queue_obj as *mut c_void);
        }
    }
    if dropped_len > 0 {
        let prev = q.op_count.fetch_sub(dropped_len, Ordering::AcqRel);
        if prev <= dropped_len {
            let _g = q.wait_mu.lock().unwrap();
            q.wait_cv.notify_all();
        }
    }
}
extern "C" fn opq_name(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    let s = unsafe { payload_ref::<OpQueueData>(obj) }
        .map(|q| q.name.lock().unwrap().clone())
        .unwrap_or_default();
    if s.is_empty() { std::ptr::null_mut() } else { nsstring_from_str(&s) }
}
extern "C" fn opq_set_name(obj: *mut c_void, _sel: *const c_char, name: *const c_void) {
    if let Some(q) = unsafe { payload_init_if_null::<OpQueueData>(obj) } {
        *q.name.lock().unwrap() = nsstring_to_string(name).unwrap_or_default();
    }
}
extern "C" fn opq_underlying_queue(obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    unsafe { payload_ref::<OpQueueData>(obj) }
        .map(|q| q.underlying_queue.load(Ordering::Acquire) as *mut c_void)
        .unwrap_or(std::ptr::null_mut())
}
extern "C" fn opq_set_underlying_queue(obj: *mut c_void, _sel: *const c_char, gcd_q: *mut c_void) {
    let Some(q) = (unsafe { payload_init_if_null::<OpQueueData>(obj) }) else { return };
    if !gcd_q.is_null() {
        obuntu_abi_darwin::sync::dispatch_retain(gcd_q);
    }
    let old = q.underlying_queue.swap(gcd_q as usize, Ordering::AcqRel);
    if old != 0 {
        obuntu_abi_darwin::sync::dispatch_release(old as *mut c_void);
    }
}
extern "C" fn opq_count(obj: *const c_void, _sel: *const c_char) -> usize {
    unsafe { payload_ref::<OpQueueData>(obj) }.map(|q| q.op_count.load(Ordering::Acquire)).unwrap_or(0)
}
extern "C" fn opq_operations(_obj: *const c_void, _sel: *const c_char) -> *mut c_void {
    crate::collections::nsarray_from_vec(Vec::new())
}
extern "C" fn opq_wait(obj: *const c_void, _sel: *const c_char) {
    let Some(q) = (unsafe { payload_ref::<OpQueueData>(obj) }) else { return };
    if q.is_main && obuntu_abi_darwin::runloop::is_main_thread() {
        // Avoid deadlocking the main thread if it waits on mainQueue; drain main runloop briefly.
        let mut spins = 0;
        while q.op_count.load(Ordering::Acquire) > 0 && spins < 200 {
            obuntu_abi_darwin::runloop::cf_runloop_run_in_mode(std::ptr::null(), 0.005, true);
            spins += 1;
        }
        return;
    }
    let mut g = q.wait_mu.lock().unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while q.op_count.load(Ordering::Acquire) > 0 {
        let now = std::time::Instant::now();
        if now >= deadline {
            break;
        }
        let (ng, _) = q.wait_cv.wait_timeout(g, deadline - now).unwrap();
        g = ng;
    }
}

pub fn register_service_classes() {
    crate::net_archive::register_net_archive_classes();

    let notif = define_class::<NotificationData>("NSNotification", std::ptr::null());
    add_method(notif, "name", notif_name as *const c_void);
    add_method(notif, "object", notif_object as *const c_void);
    add_method(notif, "userInfo", notif_user_info as *const c_void);
    let _ = NS_NOTIF_CLS.set(notif as usize);

    let nc = define_class::<NotificationCenterData>("NSNotificationCenter", std::ptr::null());
    add_class_method(nc, "defaultCenter", nc_default as *const c_void);
    add_method(nc, "addObserver:selector:name:object:", nc_add_observer as *const c_void);
    add_method(nc, "addObserverForName:object:queue:usingBlock:", nc_add_observer_for_name_block as *const c_void);
    add_method(nc, "removeObserver:", nc_remove_observer as *const c_void);
    add_method(nc, "removeObserver:name:object:", nc_remove_observer_filtered as *const c_void);
    add_method(nc, "postNotification:", nc_post_notif as *const c_void);
    add_method(nc, "postNotificationName:object:", nc_post_simple as *const c_void);
    add_method(nc, "postNotificationName:object:userInfo:", nc_post as *const c_void);
    let _ = NS_NOTIF_CENTER_CLS.set(nc as usize);

    let timer = define_class::<TimerData>("NSTimer", std::ptr::null());
    add_class_method(timer, "timerWithTarget:selector:userInfo:repeats:", timer_create as *const c_void);
    add_class_method(timer, "timerWithTimeInterval:target:selector:userInfo:repeats:", timer_create_with_interval as *const c_void);
    add_class_method(timer, "scheduledTimerWithTimeInterval:target:selector:userInfo:repeats:", timer_scheduled_with_interval as *const c_void);
    add_class_method(timer, "timerWithTimeInterval:repeats:block:", timer_with_interval_block as *const c_void);
    add_class_method(timer, "scheduledTimerWithTimeInterval:repeats:block:", timer_scheduled_with_interval_block as *const c_void);
    add_method(timer, "fire", timer_fire as *const c_void);
    add_method(timer, "invalidate", timer_invalidate as *const c_void);
    add_method(timer, "isValid", timer_is_valid as *const c_void);
    add_method(timer, "userInfo", timer_user_info as *const c_void);
    add_method(timer, "timeInterval", timer_interval as *const c_void);
    let _ = NS_TIMER_CLS.set(timer as usize);

    let rl = define_class::<RunLoopData>("NSRunLoop", std::ptr::null());
    add_class_method(rl, "mainRunLoop", rl_main as *const c_void);
    add_class_method(rl, "currentRunLoop", rl_current as *const c_void);
    add_method(rl, "addTimer:forMode:", rl_add_timer as *const c_void);
    add_method(rl, "runMode:beforeDate:", rl_run_mode as *const c_void);
    add_method(rl, "getCFRunLoop", rl_get_cf as *const c_void);
    add_method(rl, "currentMode", rl_current_mode as *const c_void);
    let _ = NS_RUNLOOP_CLS.set(rl as usize);

    let thr = define_class::<ThreadData>("NSThread", std::ptr::null());
    add_class_method(thr, "mainThread", thread_main as *const c_void);
    add_class_method(thr, "currentThread", thread_current as *const c_void);
    add_class_method(thr, "isMainThread", thread_cls_is_main as *const c_void);
    add_class_method(thr, "isMultiThreaded", thread_is_multithreaded as *const c_void);
    add_class_method(thr, "detachNewThreadSelector:toTarget:withObject:", thread_detach as *const c_void);
    add_class_method(thr, "sleepForTimeInterval:", thread_sleep as *const c_void);
    add_method(thr, "isMainThread", thread_is_main as *const c_void);
    add_method(thr, "threadDictionary", thread_dict as *const c_void);
    add_method(thr, "name", thread_get_name as *const c_void);
    add_method(thr, "setName:", thread_set_name as *const c_void);
    let _ = NS_THREAD_CLS.set(thr as usize);

    let opq = define_class::<OpQueueData>("NSOperationQueue", std::ptr::null());
    add_class_method(opq, "mainQueue", opq_main as *const c_void);
    add_class_method(opq, "currentQueue", opq_current as *const c_void);
    add_method(opq, "init", opq_init as *const c_void);
    add_method(opq, "addOperationWithBlock:", opq_add_block as *const c_void);
    add_method(opq, "addOperation:", opq_add_operation as *const c_void);
    add_method(opq, "addOperations:waitUntilFinished:", opq_add_operations_wait as *const c_void);
    add_method(opq, "maxConcurrentOperationCount", opq_max_conc as *const c_void);
    add_method(opq, "setMaxConcurrentOperationCount:", opq_set_max_conc as *const c_void);
    add_method(opq, "qualityOfService", opq_qos as *const c_void);
    add_method(opq, "setQualityOfService:", opq_set_qos as *const c_void);
    add_method(opq, "isSuspended", opq_is_suspended as *const c_void);
    add_method(opq, "setSuspended:", opq_set_suspended as *const c_void);
    add_method(opq, "cancelAllOperations", opq_cancel_all as *const c_void);
    add_method(opq, "name", opq_name as *const c_void);
    add_method(opq, "setName:", opq_set_name as *const c_void);
    add_method(opq, "underlyingQueue", opq_underlying_queue as *const c_void);
    add_method(opq, "setUnderlyingQueue:", opq_set_underlying_queue as *const c_void);
    add_method(opq, "operationCount", opq_count as *const c_void);
    add_method(opq, "operations", opq_operations as *const c_void);
    add_method(opq, "waitUntilAllOperationsAreFinished", opq_wait as *const c_void);
    let _ = NS_OPQUEUE_CLS.set(opq as usize);
}
