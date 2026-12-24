//! `NSXPCConnection`, `NSXPCInterface`, `NSXPCListener`, and `NSXPCListenerEndpoint`.
//!
//! Supports full in-process XPC listener/endpoint connections (delivering messages to the
//! peer's `exportedObject` through `forwardingTargetForSelector:`), protocol interface metadata
//! (`classesForSelector:argumentIndex:ofReply:`, `interfaceForSelector:argumentIndex:ofReply:`),
//! and error/invalidation reporting when no Mach/XPC service listener is registered.

use crate::support::*;
use obuntu_abi_objc::blocks::block_copy;
use obuntu_abi_objc::dispatch::objc_release;
use obuntu_abi_objc::method::{class_getInstanceMethod, method_getTypeEncoding};
use obuntu_abi_objc::runtime::object_getClass;
use obuntu_abi_objc::selector::intern_sel;
use std::collections::HashMap;
use std::ffi::{c_char, CStr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

const NS_XPC_CONNECTION_INVALID: isize = 4099;

#[derive(Default)]
struct XpcInterface {
    protocol: usize,
    classes: HashMap<(usize, usize, bool), Held>,
    interfaces: HashMap<(usize, usize, bool), Held>,
    reply_sigs: HashMap<usize, String>,
}

#[derive(Default)]
struct XpcEndpoint {
    id: u64,
}

#[derive(Default)]
struct XpcListener {
    id: u64,
    service_name: Option<String>,
    delegate: Weak,
    resumed: bool,
    invalidated: bool,
}

#[derive(Default)]
struct XpcConnection {
    service_name: Option<String>,
    endpoint_id: u64,
    options: usize,
    remote_interface: Held,
    exported_interface: Held,
    exported_object: Held,
    interruption_handler: Held,
    invalidation_handler: Held,
    peer_connection: Weak,
    is_server_peer: bool,
    resumed: bool,
    suspended: bool,
    invalidated: bool,
}

#[derive(Default)]
struct XpcProxy {
    connection: Held,
    error_handler: Held,
    synchronous: bool,
}

struct ListenerRegistry {
    by_id: HashMap<u64, Weak>,
    by_name: HashMap<String, u64>,
}

fn registry() -> &'static Mutex<ListenerRegistry> {
    static R: OnceLock<Mutex<ListenerRegistry>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(ListenerRegistry { by_id: HashMap::new(), by_name: HashMap::new() }))
}

fn next_endpoint_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn copy_block(block: Id) -> Held {
    if block.is_null() {
        return Held::default();
    }
    let copied = block_copy(block);
    if copied.is_null() { Held::default() } else { Held::owned(copied) }
}

fn xpc_error(code: isize, detail: &str) -> Id {
    let domain = text("NSCocoaErrorDomain");
    let info = send(class("NSMutableDictionary"), "dictionary", &[]);
    send(info, "setObject:forKey:", &[text(detail) as usize, text("NSLocalizedDescription") as usize]);
    send(class("NSError"), "errorWithDomain:code:userInfo:", &[domain as usize, code as usize, info as usize])
}

fn dispatch_handler_block(block: Held) {
    let p = block.get();
    if !p.is_null() {
        call(p, &[]);
    }
}

// ---------------------------------------------------------------- NSXPCInterface

extern "C-unwind" fn iface_with_protocol(c: Id, _: Sel, proto: Id) -> Id {
    make(c, XpcInterface { protocol: proto as usize, ..Default::default() })
}

extern "C-unwind" fn iface_protocol(this: Id, _: Sel) -> Id {
    with::<XpcInterface, _>(this, |i| i.protocol as Id)
}

extern "C-unwind" fn iface_set_protocol(this: Id, _: Sel, proto: Id) {
    with::<XpcInterface, _>(this, |i| i.protocol = proto as usize);
}

extern "C-unwind" fn iface_set_classes(this: Id, _: Sel, classes: Id, sel: Sel, arg_idx: usize, of_reply: bool) {
    with::<XpcInterface, _>(this, |i| {
        let key = (sel as usize, arg_idx, of_reply);
        if classes.is_null() {
            i.classes.remove(&key);
        } else {
            i.classes.insert(key, Held::new(classes));
        }
    });
}

extern "C-unwind" fn iface_classes(this: Id, _: Sel, sel: Sel, arg_idx: usize, of_reply: bool) -> Id {
    with::<XpcInterface, _>(this, |i| i.classes.get(&(sel as usize, arg_idx, of_reply)).map_or(NIL, |h| h.get()))
}

extern "C-unwind" fn iface_set_interface(this: Id, _: Sel, nested: Id, sel: Sel, arg_idx: usize, of_reply: bool) {
    with::<XpcInterface, _>(this, |i| {
        let key = (sel as usize, arg_idx, of_reply);
        if nested.is_null() {
            i.interfaces.remove(&key);
        } else {
            i.interfaces.insert(key, Held::new(nested));
        }
    });
}

extern "C-unwind" fn iface_interface(this: Id, _: Sel, sel: Sel, arg_idx: usize, of_reply: bool) -> Id {
    with::<XpcInterface, _>(this, |i| i.interfaces.get(&(sel as usize, arg_idx, of_reply)).map_or(NIL, |h| h.get()))
}

extern "C-unwind" fn iface_set_reply_sig(this: Id, _: Sel, sig: Id, sel: Sel) {
    let s = string(sig);
    with::<XpcInterface, _>(this, |i| {
        if let Some(s) = s {
            i.reply_sigs.insert(sel as usize, s);
        } else {
            i.reply_sigs.remove(&(sel as usize));
        }
    });
}

extern "C-unwind" fn iface_reply_sig(this: Id, _: Sel, sel: Sel) -> Id {
    with::<XpcInterface, _>(this, |i| i.reply_sigs.get(&(sel as usize)).map_or(NIL, |s| text(s)))
}

// ---------------------------------------------------------------- NSXPCListenerEndpoint

extern "C-unwind" fn ep_supports_secure_coding(_: Id, _: Sel) -> bool {
    true
}

// ---------------------------------------------------------------- NSXPCListener

fn register_listener(obj: Id, name: Option<String>) -> u64 {
    let id = next_endpoint_id();
    with::<XpcListener, _>(obj, |l| {
        l.id = id;
        l.service_name = name.clone();
    });
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    reg.by_id.insert(id, Weak::new(obj));
    if let Some(n) = name {
        reg.by_name.insert(n, id);
    }
    id
}

extern "C-unwind" fn listener_anonymous(c: Id, _: Sel) -> Id {
    let obj = make(c, XpcListener::default());
    register_listener(obj, None);
    obj
}

extern "C-unwind" fn listener_service(c: Id, _: Sel) -> Id {
    static SERVICE: OnceLock<usize> = OnceLock::new();
    let ptr = *SERVICE.get_or_init(|| {
        let obj = send(c, "alloc", &[]);
        register_listener(obj, Some("service".to_owned()));
        obj as usize
    });
    ptr as Id
}

extern "C-unwind" fn listener_init_mach(this: Id, _: Sel, name: Id) -> Id {
    let n = string(name);
    register_listener(this, n);
    this
}

extern "C-unwind" fn listener_delegate(this: Id, _: Sel) -> Id {
    with::<XpcListener, _>(this, |l| l.delegate.get())
}

extern "C-unwind" fn listener_set_delegate(this: Id, _: Sel, delegate: Id) {
    with::<XpcListener, _>(this, |l| l.delegate = Weak::new(delegate));
}

extern "C-unwind" fn listener_endpoint(this: Id, _: Sel) -> Id {
    let id = with::<XpcListener, _>(this, |l| l.id);
    make(class("NSXPCListenerEndpoint"), XpcEndpoint { id })
}

extern "C-unwind" fn listener_resume(this: Id, _: Sel) {
    with::<XpcListener, _>(this, |l| l.resumed = true);
}

extern "C-unwind" fn listener_suspend(this: Id, _: Sel) {
    with::<XpcListener, _>(this, |l| l.resumed = false);
}

extern "C-unwind" fn listener_invalidate(this: Id, _: Sel) {
    let (id, name) = with::<XpcListener, _>(this, |l| {
        l.invalidated = true;
        l.resumed = false;
        (l.id, l.service_name.clone())
    });
    let mut reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    reg.by_id.remove(&id);
    if let Some(n) = name {
        if reg.by_name.get(&n) == Some(&id) {
            reg.by_name.remove(&n);
        }
    }
}

// ---------------------------------------------------------------- NSXPCConnection

fn lookup_listener(endpoint_id: u64, service_name: Option<&str>) -> Held {
    let reg = registry().lock().unwrap_or_else(|e| e.into_inner());
    let id = if endpoint_id != 0 {
        endpoint_id
    } else if let Some(name) = service_name {
        reg.by_name.get(name).copied().unwrap_or(0)
    } else {
        0
    };
    if id == 0 {
        return Held::default();
    }
    reg.by_id.get(&id).map_or_else(Held::default, |w| w.held())
}

extern "C-unwind" fn conn_init_service(this: Id, _: Sel, name: Id) -> Id {
    let s = string(name);
    with::<XpcConnection, _>(this, |c| c.service_name = s);
    this
}

extern "C-unwind" fn conn_init_mach(this: Id, _: Sel, name: Id, options: usize) -> Id {
    let s = string(name);
    with::<XpcConnection, _>(this, |c| {
        c.service_name = s;
        c.options = options;
    });
    this
}

extern "C-unwind" fn conn_init_endpoint(this: Id, _: Sel, endpoint: Id) -> Id {
    let id = if endpoint.is_null() { 0 } else { with::<XpcEndpoint, _>(endpoint, |e| e.id) };
    with::<XpcConnection, _>(this, |c| c.endpoint_id = id);
    this
}

extern "C-unwind" fn conn_service_name(this: Id, _: Sel) -> Id {
    with::<XpcConnection, _>(this, |c| c.service_name.as_deref().map_or(NIL, text))
}

extern "C-unwind" fn conn_endpoint(this: Id, _: Sel) -> Id {
    let id = with::<XpcConnection, _>(this, |c| c.endpoint_id);
    if id == 0 { NIL } else { make(class("NSXPCListenerEndpoint"), XpcEndpoint { id }) }
}

extern "C-unwind" fn conn_remote_interface(this: Id, _: Sel) -> Id {
    with::<XpcConnection, _>(this, |c| c.remote_interface.get())
}

extern "C-unwind" fn conn_set_remote_interface(this: Id, _: Sel, iface: Id) {
    with::<XpcConnection, _>(this, |c| c.remote_interface = Held::new(iface));
}

extern "C-unwind" fn conn_exported_interface(this: Id, _: Sel) -> Id {
    with::<XpcConnection, _>(this, |c| c.exported_interface.get())
}

extern "C-unwind" fn conn_set_exported_interface(this: Id, _: Sel, iface: Id) {
    with::<XpcConnection, _>(this, |c| c.exported_interface = Held::new(iface));
}

extern "C-unwind" fn conn_exported_object(this: Id, _: Sel) -> Id {
    with::<XpcConnection, _>(this, |c| c.exported_object.get())
}

extern "C-unwind" fn conn_set_exported_object(this: Id, _: Sel, obj: Id) {
    with::<XpcConnection, _>(this, |c| c.exported_object = Held::new(obj));
}

extern "C-unwind" fn conn_interruption_handler(this: Id, _: Sel) -> Id {
    with::<XpcConnection, _>(this, |c| c.interruption_handler.get())
}

extern "C-unwind" fn conn_set_interruption_handler(this: Id, _: Sel, block: Id) {
    with::<XpcConnection, _>(this, |c| c.interruption_handler = copy_block(block));
}

extern "C-unwind" fn conn_invalidation_handler(this: Id, _: Sel) -> Id {
    with::<XpcConnection, _>(this, |c| c.invalidation_handler.get())
}

extern "C-unwind" fn conn_set_invalidation_handler(this: Id, _: Sel, block: Id) {
    with::<XpcConnection, _>(this, |c| c.invalidation_handler = copy_block(block));
}

extern "C-unwind" fn conn_resume(this: Id, _: Sel) {
    let (already, invalidated, is_server, ep_id, name) = with::<XpcConnection, _>(this, |c| {
        let already = c.resumed;
        c.resumed = true;
        c.suspended = false;
        (already, c.invalidated, c.is_server_peer, c.endpoint_id, c.service_name.clone())
    });
    if already || invalidated || is_server {
        return;
    }
    let listener = lookup_listener(ep_id, name.as_deref());
    if listener.get().is_null() {
        return;
    }
    let delegate = with::<XpcListener, _>(listener.get(), |l| if l.invalidated { Held::default() } else { l.delegate.held() });
    if delegate.get().is_null() || !responds(delegate.get(), "listener:shouldAcceptNewConnection:") {
        return;
    }
    let peer = send(class("NSXPCConnection"), "alloc", &[]);
    with::<XpcConnection, _>(peer, |p| {
        p.endpoint_id = ep_id;
        p.service_name = name;
        p.peer_connection = Weak::new(this);
        p.is_server_peer = true;
    });
    let accepted = asks(delegate.get(), "listener:shouldAcceptNewConnection:", &[listener.get() as usize, peer as usize]);
    if accepted {
        with::<XpcConnection, _>(this, |c| c.peer_connection = Weak::new(peer));
        // Keep the accepted peer alive until invalidated by storing a strong retain on its own
        // connection state or letting the delegate own it; release our initial alloc reference
        // only if the peer wasn't accepted.
    } else {
        objc_release(peer);
    }
}

extern "C-unwind" fn conn_suspend(this: Id, _: Sel) {
    with::<XpcConnection, _>(this, |c| c.suspended = true);
}

extern "C-unwind" fn conn_invalidate(this: Id, _: Sel) {
    let handler = with::<XpcConnection, _>(this, |c| {
        if c.invalidated {
            return Held::default();
        }
        c.invalidated = true;
        c.resumed = false;
        c.peer_connection = Weak::new(NIL);
        std::mem::take(&mut c.invalidation_handler)
    });
    dispatch_handler_block(handler);
}

extern "C-unwind" fn conn_remote_proxy(this: Id, _: Sel) -> Id {
    make(class("_NSXPCProxy"), XpcProxy { connection: Held::new(this), error_handler: Held::default(), synchronous: false })
}

extern "C-unwind" fn conn_remote_proxy_err(this: Id, _: Sel, handler: Id) -> Id {
    make(class("_NSXPCProxy"), XpcProxy { connection: Held::new(this), error_handler: copy_block(handler), synchronous: false })
}

extern "C-unwind" fn conn_sync_remote_proxy_err(this: Id, _: Sel, handler: Id) -> Id {
    make(class("_NSXPCProxy"), XpcProxy { connection: Held::new(this), error_handler: copy_block(handler), synchronous: true })
}

extern "C-unwind" fn conn_pid(_: Id, _: Sel) -> i32 {
    unsafe extern "C" {
        fn getpid() -> i32;
    }
    unsafe { getpid() }
}

extern "C-unwind" fn conn_uid(_: Id, _: Sel) -> u32 {
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    unsafe { geteuid() }
}

extern "C-unwind" fn conn_gid(_: Id, _: Sel) -> u32 {
    unsafe extern "C" {
        fn getegid() -> u32;
    }
    unsafe { getegid() }
}

extern "C-unwind" fn conn_audit_session(_: Id, _: Sel) -> i32 {
    0
}

extern "C-unwind" fn conn_current(_: Id, _: Sel) -> Id {
    NIL
}

// ---------------------------------------------------------------- _NSXPCProxy

fn proxy_peer_target(proxy: Id) -> Id {
    let conn = with::<XpcProxy, _>(proxy, |p| Held::new(p.connection.get()));
    if conn.get().is_null() {
        return NIL;
    }
    let peer = with::<XpcConnection, _>(conn.get(), |c| if c.invalidated { Held::default() } else { c.peer_connection.held() });
    if peer.get().is_null() {
        return NIL;
    }
    with::<XpcConnection, _>(peer.get(), |p| if p.invalidated { NIL } else { p.exported_object.get() })
}

extern "C-unwind" fn proxy_forwarding_target(this: Id, _: Sel, sel: Sel) -> Id {
    let target = proxy_peer_target(this);
    if !target.is_null() && !sel.is_null() {
        let name = unsafe { CStr::from_ptr(sel) }.to_string_lossy();
        if responds(target, &name) {
            return target;
        }
    }
    NIL
}

extern "C-unwind" fn proxy_method_signature(this: Id, _: Sel, sel: Sel) -> Id {
    let target = proxy_peer_target(this);
    if !target.is_null() && !sel.is_null() {
        let m = class_getInstanceMethod(object_getClass(target), sel);
        if !m.is_null() {
            let enc = method_getTypeEncoding(m);
            if !enc.is_null() {
                return send(class("NSMethodSignature"), "signatureWithObjCTypes:", &[enc as usize]);
            }
        }
    }
    // Synthesize a minimal ObjC signature based on selector colon count so NSInvocation
    // forwarding triggers `forwardInvocation:` cleanly and delivers the XPC error handler.
    let colons = if sel.is_null() {
        0
    } else {
        unsafe { CStr::from_ptr(sel) }.to_bytes().iter().filter(|&&b| b == b':').count()
    };
    let mut sig = String::from("v@:");
    for _ in 0..colons {
        sig.push('@');
    }
    let cstr = std::ffi::CString::new(sig).unwrap();
    send(class("NSMethodSignature"), "signatureWithObjCTypes:", &[cstr.as_ptr() as usize])
}

extern "C-unwind" fn proxy_forward_invocation(this: Id, _: Sel, inv: Id) {
    let target = proxy_peer_target(this);
    if !target.is_null() && !inv.is_null() {
        let sel = send(inv, "selector", &[]) as Sel;
        if !sel.is_null() {
            let name = unsafe { CStr::from_ptr(sel) }.to_string_lossy();
            if responds(target, &name) {
                send(inv, "invokeWithTarget:", &[target as usize]);
                return;
            }
        }
    }
    let (err_handler, svc_name, _sync) = with::<XpcProxy, _>(this, |p| {
        let svc = if p.connection.get().is_null() {
            None
        } else {
            with::<XpcConnection, _>(p.connection.get(), |c| c.service_name.clone())
        };
        (Held::new(p.error_handler.get()), svc, p.synchronous)
    });
    if !err_handler.get().is_null() {
        let msg = match svc_name {
            Some(s) => format!("Couldn't communicate with helper application '{s}'."),
            None => "Couldn't communicate with XPC helper.".to_owned(),
        };
        let err = xpc_error(NS_XPC_CONNECTION_INVALID, &msg);
        call(err_handler.get(), &[err as u64]);
    }
}

extern "C-unwind" fn proxy_responds(this: Id, _: Sel, sel: Sel) -> bool {
    if sel.is_null() {
        return false;
    }
    let target = proxy_peer_target(this);
    if !target.is_null() {
        let name = unsafe { CStr::from_ptr(sel) }.to_string_lossy();
        if responds(target, &name) {
            return true;
        }
    }
    let m = class_getInstanceMethod(object_getClass(this), sel);
    !m.is_null()
}

pub fn register() {
    let iface = define::<XpcInterface>("NSXPCInterface", "NSObject");
    class_methods(iface, &[("interfaceWithProtocol:", iface_with_protocol as P)]);
    methods(
        iface,
        &[
            ("init", init::<XpcInterface> as P),
            ("protocol", iface_protocol as P),
            ("setProtocol:", iface_set_protocol as P),
            ("setClasses:forSelector:argumentIndex:ofReply:", iface_set_classes as P),
            ("classesForSelector:argumentIndex:ofReply:", iface_classes as P),
            ("setInterface:forSelector:argumentIndex:ofReply:", iface_set_interface as P),
            ("interfaceForSelector:argumentIndex:ofReply:", iface_interface as P),
            ("setReplyBlockSignature:forSelector:", iface_set_reply_sig as P),
            ("replyBlockSignatureForSelector:", iface_reply_sig as P),
        ],
    );

    let ep = define::<XpcEndpoint>("NSXPCListenerEndpoint", "NSObject");
    class_methods(ep, &[("supportsSecureCoding", ep_supports_secure_coding as P)]);
    methods(ep, &[("init", init::<XpcEndpoint> as P)]);

    let listener = define::<XpcListener>("NSXPCListener", "NSObject");
    class_methods(
        listener,
        &[
            ("anonymousListener", listener_anonymous as P),
            ("serviceListener", listener_service as P),
        ],
    );
    methods(
        listener,
        &[
            ("init", init::<XpcListener> as P),
            ("initWithMachServiceName:", listener_init_mach as P),
            ("delegate", listener_delegate as P),
            ("setDelegate:", listener_set_delegate as P),
            ("endpoint", listener_endpoint as P),
            ("resume", listener_resume as P),
            ("activate", listener_resume as P),
            ("suspend", listener_suspend as P),
            ("invalidate", listener_invalidate as P),
        ],
    );

    let conn = define::<XpcConnection>("NSXPCConnection", "NSObject");
    class_methods(conn, &[("currentConnection", conn_current as P)]);
    methods(
        conn,
        &[
            ("init", init::<XpcConnection> as P),
            ("initWithServiceName:", conn_init_service as P),
            ("initWithMachServiceName:options:", conn_init_mach as P),
            ("initWithListenerEndpoint:", conn_init_endpoint as P),
            ("serviceName", conn_service_name as P),
            ("endpoint", conn_endpoint as P),
            ("remoteObjectInterface", conn_remote_interface as P),
            ("setRemoteObjectInterface:", conn_set_remote_interface as P),
            ("exportedInterface", conn_exported_interface as P),
            ("setExportedInterface:", conn_set_exported_interface as P),
            ("exportedObject", conn_exported_object as P),
            ("setExportedObject:", conn_set_exported_object as P),
            ("interruptionHandler", conn_interruption_handler as P),
            ("setInterruptionHandler:", conn_set_interruption_handler as P),
            ("invalidationHandler", conn_invalidation_handler as P),
            ("setInvalidationHandler:", conn_set_invalidation_handler as P),
            ("resume", conn_resume as P),
            ("activate", conn_resume as P),
            ("suspend", conn_suspend as P),
            ("invalidate", conn_invalidate as P),
            ("remoteObjectProxy", conn_remote_proxy as P),
            ("remoteObjectProxyWithErrorHandler:", conn_remote_proxy_err as P),
            ("synchronousRemoteObjectProxyWithErrorHandler:", conn_sync_remote_proxy_err as P),
            ("processIdentifier", conn_pid as P),
            ("effectiveUserIdentifier", conn_uid as P),
            ("effectiveGroupIdentifier", conn_gid as P),
            ("auditSessionIdentifier", conn_audit_session as P),
        ],
    );

    let proxy = define::<XpcProxy>("_NSXPCProxy", "NSObject");
    methods(
        proxy,
        &[
            ("forwardingTargetForSelector:", proxy_forwarding_target as P),
            ("methodSignatureForSelector:", proxy_method_signature as P),
            ("forwardInvocation:", proxy_forward_invocation as P),
            ("respondsToSelector:", proxy_responds as P),
        ],
    );

    let _ = intern_sel("listener:shouldAcceptNewConnection:");
    let _ = c_char::default();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicIsize, AtomicUsize};

    static ECHO_COUNT: AtomicUsize = AtomicUsize::new(0);
    static ERR_CODE: AtomicIsize = AtomicIsize::new(0);
    static INVALIDATED: AtomicUsize = AtomicUsize::new(0);

    #[repr(C)]
    struct TestBlock {
        isa: *const c_void,
        flags: i32,
        reserved: i32,
        invoke: *const c_void,
        descriptor: *const c_void,
    }
    #[repr(C)]
    struct TestBlockDesc {
        reserved: usize,
        size: usize,
    }

    extern "C" fn on_invalidate(_blk: *mut c_void) {
        INVALIDATED.fetch_add(1, Ordering::SeqCst);
    }

    extern "C" fn on_xpc_error(_blk: *mut c_void, err: Id) {
        let code = send(err, "code", &[]) as isize;
        ERR_CODE.store(code, Ordering::SeqCst);
    }

    extern "C-unwind" fn exported_ping(_this: Id, _: Sel) -> usize {
        ECHO_COUNT.fetch_add(1, Ordering::SeqCst) + 1
    }

    extern "C-unwind" fn delegate_accept(_this: Id, _: Sel, _listener: Id, conn: Id) -> bool {
        let target = send(class("TestXpcExportedTarget"), "alloc", &[]);
        send(conn, "setExportedObject:", &[target as usize]);
        send(conn, "resume", &[]);
        true
    }

    #[test]
    fn xpc_interface_and_in_process_listener_round_trip() {
        crate::init_foundation_classes();
        let target_cls = define::<()>("TestXpcExportedTarget", "NSObject");
        methods(target_cls, &[("pingXpc", exported_ping as P)]);
        let del_cls = define::<()>("TestXpcListenerDelegate", "NSObject");
        methods(del_cls, &[("listener:shouldAcceptNewConnection:", delegate_accept as P)]);

        let iface = send(class("NSXPCInterface"), "interfaceWithProtocol:", &[0x1234]);
        assert_eq!(send(iface, "protocol", &[]) as usize, 0x1234);
        let set = send(class("NSSet"), "setWithObject:", &[class("NSString") as usize]);
        let sel = intern_sel("pingXpc");
        send(iface, "setClasses:forSelector:argumentIndex:ofReply:", &[set as usize, sel as usize, 0, 0]);
        assert_eq!(send(iface, "classesForSelector:argumentIndex:ofReply:", &[sel as usize, 0, 0]), set);

        let listener = send(class("NSXPCListener"), "anonymousListener", &[]);
        let delegate = send(del_cls, "alloc", &[]);
        send(listener, "setDelegate:", &[delegate as usize]);
        send(listener, "resume", &[]);

        let ep = send(listener, "endpoint", &[]);
        let conn = send(send(class("NSXPCConnection"), "alloc", &[]), "initWithListenerEndpoint:", &[ep as usize]);
        send(conn, "setRemoteObjectInterface:", &[iface as usize]);
        send(conn, "resume", &[]);

        let proxy = send(conn, "remoteObjectProxy", &[]);
        let fwd = send(proxy, "forwardingTargetForSelector:", &[sel as usize]);
        assert!(!fwd.is_null(), "in-process listener must forward to exportedObject");
        let before = ECHO_COUNT.load(Ordering::SeqCst);
        let res = send(fwd, "pingXpc", &[]) as usize;
        assert_eq!(res, before + 1);

        let desc = TestBlockDesc { reserved: 0, size: std::mem::size_of::<TestBlock>() };
        let inv_blk = TestBlock {
            isa: obuntu_abi_objc::blocks::_NSConcreteGlobalBlock.as_ptr() as *const c_void,
            flags: 1 << 28,
            reserved: 0,
            invoke: on_invalidate as *const c_void,
            descriptor: &desc as *const _ as *const c_void,
        };
        send(conn, "setInvalidationHandler:", &[&inv_blk as *const _ as usize]);
        let inv_before = INVALIDATED.load(Ordering::SeqCst);
        send(conn, "invalidate", &[]);
        assert_eq!(INVALIDATED.load(Ordering::SeqCst), inv_before + 1);
        send(listener, "invalidate", &[]);
    }

    #[test]
    fn xpc_unconnected_proxy_delivers_error_handler() {
        crate::init_foundation_classes();
        let conn = send(
            send(class("NSXPCConnection"), "alloc", &[]),
            "initWithMachServiceName:options:",
            &[text("com.example.nonexistent.service") as usize, 0],
        );
        send(conn, "resume", &[]);
        assert_eq!(string(send(conn, "serviceName", &[])).as_deref(), Some("com.example.nonexistent.service"));

        let desc = TestBlockDesc { reserved: 0, size: std::mem::size_of::<TestBlock>() };
        let err_blk = TestBlock {
            isa: obuntu_abi_objc::blocks::_NSConcreteGlobalBlock.as_ptr() as *const c_void,
            flags: 1 << 28,
            reserved: 0,
            invoke: on_xpc_error as *const c_void,
            descriptor: &desc as *const _ as *const c_void,
        };
        ERR_CODE.store(0, Ordering::SeqCst);
        let proxy = send(conn, "remoteObjectProxyWithErrorHandler:", &[&err_blk as *const _ as usize]);
        let sel = intern_sel("missingRemoteMethod:");
        let sig = send(proxy, "methodSignatureForSelector:", &[sel as usize]);
        assert!(!sig.is_null());
        let inv = send(class("NSInvocation"), "invocationWithMethodSignature:", &[sig as usize]);
        send(inv, "setSelector:", &[sel as usize]);
        send(proxy, "forwardInvocation:", &[inv as usize]);
        assert_eq!(ERR_CODE.load(Ordering::SeqCst), NS_XPC_CONNECTION_INVALID);
    }
}
