//! Local CFNotificationCenter. Delivery is synchronous on the posting thread.

use super::{alloc_obj, header, release, retain, CFTypeRef, TYPE_NOTIFICATION};
use std::sync::Mutex;

type Callback = extern "C" fn(CFTypeRef, *const u8, CFTypeRef, *const u8, CFTypeRef);

struct Observer {
    observer: *const u8,
    callback: Callback,
    name: CFTypeRef,
    object: *const u8,
}
unsafe impl Send for Observer {}

#[repr(C)]
struct Obj {
    _hdr: super::Header,
    observers: Mutex<Vec<Observer>>,
}

fn center() -> CFTypeRef {
    static S: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *S.get_or_init(|| {
        alloc_obj(Obj { _hdr: header(TYPE_NOTIFICATION, true, false), observers: Mutex::new(Vec::new()) }) as usize
    }) as CFTypeRef
}

/// The Darwin (notify(3)-style) and distributed centers. Each is its own center;
/// delivery stays inside this process, which is where every observer an Obuntu Mac
/// app registers lives (other Mac processes are separate programs on this system).
fn darwin_center() -> CFTypeRef {
    static S: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *S.get_or_init(|| alloc_obj(Obj { _hdr: header(TYPE_NOTIFICATION, true, false), observers: Mutex::new(Vec::new()) }) as usize) as CFTypeRef
}
fn distributed_center() -> CFTypeRef {
    static S: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *S.get_or_init(|| alloc_obj(Obj { _hdr: header(TYPE_NOTIFICATION, true, false), observers: Mutex::new(Vec::new()) }) as usize) as CFTypeRef
}
pub(super) unsafe extern "C" fn cf_notification_get_darwin() -> CFTypeRef {
    darwin_center()
}
pub(super) unsafe extern "C" fn cf_notification_get_distributed() -> CFTypeRef {
    distributed_center()
}

fn obj(p: CFTypeRef) -> Option<&'static Obj> {
    if p.is_null() {
        return None;
    }
    if super::type_id(p) != TYPE_NOTIFICATION as usize {
        return None;
    }
    Some(unsafe { &*(p as *const Obj) })
}

pub(super) fn destroy(p: CFTypeRef) {
    let o = unsafe { Box::from_raw(p as *mut Obj) };
    let obs = o.observers.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect::<Vec<_>>();
    for ob in obs {
        if !ob.name.is_null() {
            release(ob.name);
        }
    }
}

fn lock(p: CFTypeRef) -> Option<std::sync::MutexGuard<'static, Vec<Observer>>> {
    let o = obj(p)?;
    let g = o.observers.lock().unwrap_or_else(|e| e.into_inner());
    Some(unsafe { std::mem::transmute(g) })
}

pub(super) fn lookup(n: &str) -> Option<u64> {
    match n {
        "CFNotificationCenterGetTypeID" => Some(cf_notification_get_type_id as u64),
        "CFNotificationCenterGetLocalCenter" => Some(cf_notification_get_local as u64),
        "CFNotificationCenterGetDarwinNotifyCenter" => Some(cf_notification_get_darwin as u64),
        "CFNotificationCenterGetDistributedCenter" => Some(cf_notification_get_distributed as u64),
        "CFNotificationCenterAddObserver" => Some(cf_notification_add_observer as u64),
        "CFNotificationCenterRemoveObserver" => Some(cf_notification_remove_observer as u64),
        "CFNotificationCenterRemoveEveryObserver" => Some(cf_notification_remove_every as u64),
        "CFNotificationCenterPostNotification" => Some(cf_notification_post as u64),
        "CFNotificationCenterPostNotificationWithOptions" => Some(cf_notification_post as u64),
        _ => None,
    }
}

pub(super) unsafe extern "C" fn cf_notification_get_type_id() -> usize {
    TYPE_NOTIFICATION as usize
}
pub(super) unsafe extern "C" fn cf_notification_get_local() -> CFTypeRef {
    center()
}
pub(super) unsafe extern "C" fn cf_notification_add_observer(
    center: CFTypeRef,
    observer: *const u8,
    callback: Option<Callback>,
    name: CFTypeRef,
    object: *const u8,
    _suspension: i64,
) {
    let Some(callback) = callback else { return };
    let Some(c) = obj(if center.is_null() { cf_notification_get_local() } else { center }) else { return };
    if !name.is_null() {
        retain(name);
    }
    c.observers.lock().unwrap_or_else(|e| e.into_inner()).push(Observer { observer, callback, name, object });
}
pub(super) unsafe extern "C" fn cf_notification_remove_observer(center: CFTypeRef, observer: *const u8, name: CFTypeRef, object: *const u8) {
    let target = if center.is_null() { cf_notification_get_local() } else { center };
    let Some(mut g) = lock(target) else { return };
    let mut dropped = Vec::new();
    g.retain(|ob| {
        if ob.observer != observer {
            return true;
        }
        if !name.is_null() && !super::equal(ob.name, name) {
            return true;
        }
        if !object.is_null() && ob.object != object {
            return true;
        }
        dropped.push(ob.name);
        false
    });
    drop(g);
    for n in dropped {
        if !n.is_null() {
            release(n);
        }
    }
}
pub(super) unsafe extern "C" fn cf_notification_remove_every(center: CFTypeRef, observer: *const u8) {
    cf_notification_remove_observer(center, observer, std::ptr::null(), std::ptr::null());
}
pub(super) unsafe extern "C" fn cf_notification_post(center: CFTypeRef, name: CFTypeRef, object: *const u8, info: CFTypeRef, _deliver: u8) {
    let target = if center.is_null() { cf_notification_get_local() } else { center };
    let calls: Vec<(Callback, *const u8)> = {
        let Some(g) = lock(target) else { return };
        g.iter()
            .filter(|ob| {
                let name_ok = ob.name.is_null() || super::equal(ob.name, name);
                let obj_ok = ob.object.is_null() || ob.object == object;
                name_ok && obj_ok
            })
            .map(|ob| (ob.callback, ob.observer))
            .collect()
    };
    for (cb, observer) in calls {
        // The Darwin center carries no object or user info (as on macOS).
        if target == darwin_center() {
            cb(target, observer, name, std::ptr::null(), std::ptr::null());
        } else {
            cb(target, observer, name, object, info);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static HITS: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn on_note(_c: CFTypeRef, _obs: *const u8, name: CFTypeRef, _obj: *const u8, _info: CFTypeRef) {
        if super::super::string::to_string(name).as_deref() == Some("ping") {
            HITS.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn post_reaches_observer() {
        HITS.store(0, Ordering::SeqCst);
        let c = unsafe { cf_notification_get_local() };
        let name = super::super::string::from_str("ping");
        unsafe { cf_notification_add_observer(c, 1 as *const u8, Some(on_note), name, std::ptr::null(), 0) };
        unsafe { cf_notification_post(c, name, std::ptr::null(), std::ptr::null(), 1) };
        assert_eq!(HITS.load(Ordering::SeqCst), 1);
        unsafe { cf_notification_remove_every(c, 1 as *const u8) };
        unsafe { cf_notification_post(c, name, std::ptr::null(), std::ptr::null(), 1) };
        assert_eq!(HITS.load(Ordering::SeqCst), 1);
        super::super::release(name);
    }
}
