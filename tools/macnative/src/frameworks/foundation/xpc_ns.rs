//! NSXPCConnection / NSXPCListener / NSXPCInterface / NSXPCListenerEndpoint.
//! These classes wrap `frameworks/xpc.rs` and track real ObjC properties, handlers,
//! and proxy error callbacks.

use super::super::blocks;
use super::super::objc;
use super::super::xpc;
use super::support::{class, ns, Class};
use std::collections::HashMap;
use std::ffi::{c_char, CStr};
use std::sync::{LazyLock, Mutex};

#[derive(Default)]
struct ConnState {
    xpc_conn: u64,
    service_name: String,
    remote_iface: u64,
    exported_iface: u64,
    exported_obj: u64,
    invalidation_handler: u64,
    interruption_handler: u64,
    resumed: bool,
    invalidated: bool,
}

static CONNS: LazyLock<Mutex<HashMap<u64, ConnState>>> = LazyLock::new(Default::default);
static IFACE_PROTOS: LazyLock<Mutex<HashMap<u64, u64>>> = LazyLock::new(Default::default);
static LISTENER_DELS: LazyLock<Mutex<HashMap<u64, u64>>> = LazyLock::new(Default::default);

fn with_conn<R>(obj: u64, f: impl FnOnce(&mut ConnState) -> R) -> R {
    let mut g = CONNS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.entry(obj).or_default())
}

fn ns_str(p: u64) -> String {
    if p == 0 {
        return String::new();
    }
    unsafe {
        let s = objc::msg_send(p, "UTF8String", &[]);
        if s == 0 { String::new() } else { CStr::from_ptr(s as *const c_char).to_string_lossy().into_owned() }
    }
}

extern "C" fn conn_init_service(this: u64, _sel: u64, name: u64) -> u64 {
    let s = ns_str(name);
    let c = xpc::ns_connect(&s, false);
    with_conn(this, |st| { st.xpc_conn = c; st.service_name = s; });
    this
}
extern "C" fn conn_init_mach(this: u64, _sel: u64, name: u64, options: u64) -> u64 {
    let s = ns_str(name);
    let c = xpc::ns_connect(&s, options & 1 != 0);
    with_conn(this, |st| { st.xpc_conn = c; st.service_name = s; });
    this
}
extern "C" fn conn_init_endpoint(this: u64, _sel: u64, _ep: u64) -> u64 {
    with_conn(this, |_| {});
    this
}
extern "C" fn conn_resume(this: u64, _sel: u64) {
    let c = with_conn(this, |st| { st.resumed = true; st.xpc_conn });
    xpc::ns_resume(c);
}
extern "C" fn conn_suspend(this: u64, _sel: u64) {
    with_conn(this, |st| st.resumed = false);
}
extern "C" fn conn_invalidate(this: u64, _sel: u64) {
    let (c, h) = with_conn(this, |st| {
        st.invalidated = true;
        (st.xpc_conn, std::mem::replace(&mut st.invalidation_handler, 0))
    });
    xpc::ns_cancel(c);
    if h != 0 {
        blocks::invoke_args(h as *mut u8, &[]);
        blocks::release(h as *mut u8);
    }
}
extern "C" fn conn_service_name(this: u64, _sel: u64) -> u64 {
    let s = with_conn(this, |st| st.service_name.clone());
    ns(&s)
}
extern "C" fn conn_remote_iface(this: u64, _sel: u64) -> u64 { with_conn(this, |st| st.remote_iface) }
extern "C" fn conn_set_remote_iface(this: u64, _sel: u64, iface: u64) {
    if iface != 0 { unsafe { objc::msg_send(iface, "retain", &[]) }; }
    with_conn(this, |st| st.remote_iface = iface);
}
extern "C" fn conn_exported_iface(this: u64, _sel: u64) -> u64 { with_conn(this, |st| st.exported_iface) }
extern "C" fn conn_set_exported_iface(this: u64, _sel: u64, iface: u64) {
    if iface != 0 { unsafe { objc::msg_send(iface, "retain", &[]) }; }
    with_conn(this, |st| st.exported_iface = iface);
}
extern "C" fn conn_exported_obj(this: u64, _sel: u64) -> u64 { with_conn(this, |st| st.exported_obj) }
extern "C" fn conn_set_exported(this: u64, _sel: u64, obj: u64) {
    if obj != 0 { unsafe { objc::msg_send(obj, "retain", &[]) }; }
    with_conn(this, |st| st.exported_obj = obj);
}
extern "C" fn conn_inval_handler(this: u64, _sel: u64) -> u64 { with_conn(this, |st| st.invalidation_handler) }
extern "C" fn conn_set_inval_handler(this: u64, _sel: u64, h: u64) {
    let copied = if h != 0 { blocks::copy(h as *const u8) as u64 } else { 0 };
    let old = with_conn(this, |st| std::mem::replace(&mut st.invalidation_handler, copied));
    if old != 0 { blocks::release(old as *mut u8); }
}
extern "C" fn conn_inter_handler(this: u64, _sel: u64) -> u64 { with_conn(this, |st| st.interruption_handler) }
extern "C" fn conn_set_inter_handler(this: u64, _sel: u64, h: u64) {
    let copied = if h != 0 { blocks::copy(h as *const u8) as u64 } else { 0 };
    let old = with_conn(this, |st| std::mem::replace(&mut st.interruption_handler, copied));
    if old != 0 { blocks::release(old as *mut u8); }
}
struct ProxyState {
    conn: u64,
    err_handler: u64,
}
static PROXIES: LazyLock<Mutex<HashMap<u64, ProxyState>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn make_proxy(conn: u64, err_handler: u64) -> u64 {
    let p = unsafe { objc::msg_send(class("_NSXPCConnectionProxy"), "alloc", &[]) };
    let p = unsafe { objc::msg_send(p, "init", &[]) };
    let copied = if err_handler != 0 { blocks::copy(err_handler as *const u8) as u64 } else { 0 };
    if conn != 0 {
        unsafe { objc::msg_send(conn, "retain", &[]) };
    }
    PROXIES.lock().unwrap_or_else(|e| e.into_inner()).insert(p, ProxyState { conn, err_handler: copied });
    objc::push_autorelease(p)
}

extern "C" fn proxy_resolve_inst(cls: u64, _sel: u64, target_sel: u64) -> u8 {
    if target_sel == 0 {
        return 0;
    }
    let name = unsafe { std::ffi::CStr::from_ptr(target_sel as *const std::ffi::c_char).to_string_lossy() };
    if !name.is_empty() {
        objc::add_method(cls, &name, proxy_dispatch as u64, "@@:", false);
        return 1;
    }
    0
}

extern "C" fn proxy_responds(_this: u64, _sel: u64, _target: u64) -> u8 { 1 }
extern "C" fn proxy_is_proxy(_this: u64, _sel: u64) -> u8 { 1 }

extern "C" fn proxy_dispatch(this: u64, _sel: u64) -> u64 {
    let (conn, err_handler) = PROXIES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&this)
        .map(|s| (s.conn, s.err_handler))
        .unwrap_or((0, 0));
    let inval = conn == 0 || with_conn(conn, |st| st.invalidated || st.xpc_conn == 0);
    if inval && err_handler != 0 {
        let dom = ns("NSCocoaErrorDomain");
        let err = unsafe { objc::msg_send(class("NSError"), "errorWithDomain:code:userInfo:", &[dom, 4099, 0]) };
        blocks::invoke_args(err_handler as *mut u8, &[err]);
    }
    0
}

extern "C" fn proxy_dealloc(this: u64, _sel: u64) {
    if let Some(st) = PROXIES.lock().unwrap_or_else(|e| e.into_inner()).remove(&this) {
        if st.err_handler != 0 {
            blocks::release(st.err_handler as *mut u8);
        }
        if st.conn != 0 {
            unsafe { objc::msg_send(st.conn, "release", &[]) };
        }
    }
}

extern "C" fn conn_proxy(this: u64, _sel: u64) -> u64 {
    make_proxy(this, 0)
}
extern "C" fn conn_proxy_err(this: u64, _sel: u64, err_handler: u64) -> u64 {
    make_proxy(this, err_handler)
}
extern "C" fn conn_pid(_: u64, _: u64) -> i32 { std::process::id() as i32 }
extern "C" fn conn_uid(_: u64, _: u64) -> u32 {
    extern "C" { fn geteuid() -> u32; }
    unsafe { geteuid() }
}
extern "C" fn conn_gid(_: u64, _: u64) -> u32 {
    extern "C" { fn getegid() -> u32; }
    unsafe { getegid() }
}
extern "C" fn conn_asid(_: u64, _: u64) -> i32 { 1 }
extern "C" fn conn_dealloc(this: u64, _: u64) {
    if let Some(st) = CONNS.lock().unwrap_or_else(|e| e.into_inner()).remove(&this) {
        if st.invalidation_handler != 0 { blocks::release(st.invalidation_handler as *mut u8); }
        if st.interruption_handler != 0 { blocks::release(st.interruption_handler as *mut u8); }
    }
}

extern "C" fn iface_with_protocol(_cls: u64, _sel: u64, proto: u64) -> u64 {
    let o = unsafe { objc::msg_send(objc::class_by_name("NSXPCInterface"), "alloc", &[]) };
    let o = unsafe { objc::msg_send(o, "init", &[]) };
    IFACE_PROTOS.lock().unwrap_or_else(|e| e.into_inner()).insert(o, proto);
    objc::push_autorelease(o)
}
extern "C" fn iface_proto(this: u64, _: u64) -> u64 {
    IFACE_PROTOS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).copied().unwrap_or(0)
}
extern "C" fn iface_set_proto(this: u64, _: u64, p: u64) {
    IFACE_PROTOS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, p);
}
extern "C" fn iface_nop4(_: u64, _: u64, _: u64, _: u64, _: u64, _: u8) {}
extern "C" fn iface_classes(_: u64, _: u64, _: u64, _: u64, _: u8) -> u64 {
    unsafe { objc::msg_send(class("NSSet"), "set", &[]) }
}

extern "C" fn listener_init(this: u64, _sel: u64, name: u64) -> u64 {
    let s = ns_str(name);
    let c = xpc::ns_connect(&s, true);
    with_conn(this, |st| { st.xpc_conn = c; st.service_name = s; });
    this
}
extern "C" fn listener_anon(cls: u64, _sel: u64) -> u64 {
    let o = unsafe { objc::msg_send(cls, "alloc", &[]) };
    let o = unsafe { objc::msg_send(o, "init", &[]) };
    objc::push_autorelease(o)
}
extern "C" fn listener_endpoint(_: u64, _: u64) -> u64 {
    let o = unsafe { objc::msg_send(class("NSXPCListenerEndpoint"), "alloc", &[]) };
    let o = unsafe { objc::msg_send(o, "init", &[]) };
    objc::push_autorelease(o)
}
extern "C" fn listener_resume(this: u64, _sel: u64) {
    let c = with_conn(this, |st| { st.resumed = true; st.xpc_conn });
    xpc::ns_resume(c);
}
extern "C" fn listener_suspend(this: u64, _sel: u64) {
    with_conn(this, |st| st.resumed = false);
}
extern "C" fn listener_invalidate(this: u64, _sel: u64) {
    let c = with_conn(this, |st| { st.invalidated = true; st.xpc_conn });
    xpc::ns_cancel(c);
}
extern "C" fn listener_delegate(this: u64, _sel: u64) -> u64 {
    LISTENER_DELS.lock().unwrap_or_else(|e| e.into_inner()).get(&this).copied().unwrap_or(0)
}
extern "C" fn listener_set_delegate(this: u64, _sel: u64, delegate: u64) {
    LISTENER_DELS.lock().unwrap_or_else(|e| e.into_inner()).insert(this, delegate);
}

pub fn register() {
    let _ = Class::new("_NSXPCConnectionProxy", "NSObject")
        .meta("resolveInstanceMethod:", proxy_resolve_inst as *const (), "B@::")
        .inst("respondsToSelector:", proxy_responds as *const (), "B@::")
        .inst("isProxy", proxy_is_proxy as *const (), "B@:")
        .inst("dealloc", proxy_dealloc as *const (), "v@:");
    let _ = Class::new("NSXPCListenerEndpoint", "NSObject");
    let _ = Class::new("NSXPCInterface", "NSObject")
        .meta("interfaceWithProtocol:", iface_with_protocol as *const (), "@@:@")
        .inst("protocol", iface_proto as *const (), "@@:")
        .inst("setProtocol:", iface_set_proto as *const (), "v@:@")
        .inst("setClasses:forSelector:argumentIndex:ofReply:", iface_nop4 as *const (), "v@:@:QB")
        .inst("classesForSelector:argumentIndex:ofReply:", iface_classes as *const (), "@@::QB")
        .inst("setInterface:forSelector:argumentIndex:ofReply:", iface_nop4 as *const (), "v@:@:QB");
    let _ = Class::new("NSXPCConnection", "NSObject")
        .inst("initWithServiceName:", conn_init_service as *const (), "@@:@")
        .inst("initWithMachServiceName:options:", conn_init_mach as *const (), "@@:@Q")
        .inst("initWithListenerEndpoint:", conn_init_endpoint as *const (), "@@:@")
        .inst("serviceName", conn_service_name as *const (), "@@:")
        .inst("resume", conn_resume as *const (), "v@:")
        .inst("activate", conn_resume as *const (), "v@:")
        .inst("suspend", conn_suspend as *const (), "v@:")
        .inst("invalidate", conn_invalidate as *const (), "v@:")
        .inst("remoteObjectInterface", conn_remote_iface as *const (), "@@:")
        .inst("setRemoteObjectInterface:", conn_set_remote_iface as *const (), "v@:@")
        .inst("exportedInterface", conn_exported_iface as *const (), "@@:")
        .inst("setExportedInterface:", conn_set_exported_iface as *const (), "v@:@")
        .inst("exportedObject", conn_exported_obj as *const (), "@@:")
        .inst("setExportedObject:", conn_set_exported as *const (), "v@:@")
        .inst("invalidationHandler", conn_inval_handler as *const (), "@?@:")
        .inst("setInvalidationHandler:", conn_set_inval_handler as *const (), "v@:@?")
        .inst("interruptionHandler", conn_inter_handler as *const (), "@?@:")
        .inst("setInterruptionHandler:", conn_set_inter_handler as *const (), "v@:@?")
        .inst("remoteObjectProxy", conn_proxy as *const (), "@@:")
        .inst("remoteObjectProxyWithErrorHandler:", conn_proxy_err as *const (), "@@:@?")
        .inst("synchronousRemoteObjectProxyWithErrorHandler:", conn_proxy_err as *const (), "@@:@?")
        .inst("processIdentifier", conn_pid as *const (), "i@:")
        .inst("auditSessionIdentifier", conn_asid as *const (), "i@:")
        .inst("effectiveUserIdentifier", conn_uid as *const (), "I@:")
        .inst("effectiveGroupIdentifier", conn_gid as *const (), "I@:")
        .inst("dealloc", conn_dealloc as *const (), "v@:");
    let _ = Class::new("NSXPCListener", "NSObject")
        .meta("anonymousListener", listener_anon as *const (), "@@:")
        .meta("serviceListener", listener_anon as *const (), "@@:")
        .inst("initWithMachServiceName:", listener_init as *const (), "@@:@")
        .inst("endpoint", listener_endpoint as *const (), "@@:")
        .inst("resume", listener_resume as *const (), "v@:")
        .inst("activate", listener_resume as *const (), "v@:")
        .inst("suspend", listener_suspend as *const (), "v@:")
        .inst("invalidate", listener_invalidate as *const (), "v@:")
        .inst("delegate", listener_delegate as *const (), "@@:")
        .inst("setDelegate:", listener_set_delegate as *const (), "v@:@");
}
