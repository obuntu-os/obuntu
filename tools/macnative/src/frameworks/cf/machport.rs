//! CFMachPort. A receive right plus a run-loop source that fires when a message is waiting.

use crate::frameworks::ipc;
use super::{alloc_obj, header, CFTypeRef, TYPE_MACH_PORT};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

type Callout = extern "C" fn(CFTypeRef, *mut u8, i64, *mut std::ffi::c_void);

#[repr(C)]
struct MachObj {
    _hdr: super::Header,
    port: u32,
    valid: AtomicBool,
    callout: AtomicU64,
    info: AtomicU64,
}

fn obj(p: CFTypeRef) -> Option<&'static MachObj> {
    if p.is_null() || super::type_id(p) != TYPE_MACH_PORT as usize {
        return None;
    }
    Some(unsafe { &*(p as *const MachObj) })
}

pub(super) unsafe extern "C" fn cf_mach_port_create(_a: CFTypeRef, callout: usize, ctx: *const u8, _should_free: *mut u8) -> CFTypeRef {
    let port = ipc::allocate(ipc::MACH_PORT_RIGHT_RECEIVE).unwrap_or(0);
    cf_mach_port_create_with_port(_a, port, callout, ctx, _should_free)
}

pub(super) unsafe extern "C" fn cf_mach_port_create_with_port(_a: CFTypeRef, port: u32, callout: usize, ctx: *const u8, _should_free: *mut u8) -> CFTypeRef {
    let info = if ctx.is_null() { 0 } else { unsafe { *(ctx as *const u64) } };
    alloc_obj(MachObj {
        _hdr: header(TYPE_MACH_PORT, false, false),
        port,
        valid: AtomicBool::new(true),
        callout: AtomicU64::new(callout as u64),
        info: AtomicU64::new(info),
    }) as CFTypeRef
}

pub(super) unsafe extern "C" fn cf_mach_port_get_port(p: CFTypeRef) -> u32 {
    obj(p).map(|m| m.port).unwrap_or(0)
}

pub(super) unsafe extern "C" fn cf_mach_port_invalidate(p: CFTypeRef) {
    if let Some(m) = obj(p) {
        m.valid.store(false, Ordering::Release);
        if m.port != 0 {
            ipc::mod_refs(m.port, ipc::MACH_PORT_RIGHT_RECEIVE, -1);
        }
    }
}

pub(super) unsafe extern "C" fn cf_mach_port_get_type_id() -> usize {
    TYPE_MACH_PORT as usize
}

extern "C" fn source_perform(info: *mut std::ffi::c_void) {
    let p = info as CFTypeRef;
    let Some(m) = obj(p) else { return };
    if !m.valid.load(Ordering::Acquire) || m.port == 0 {
        return;
    }
    let mut buf = vec![0u8; 64 * 1024];
    let rc = ipc::mach_msg(
        buf.as_mut_ptr(),
        ipc::MACH_RCV_MSG | ipc::MACH_RCV_TIMEOUT,
        0,
        buf.len() as u32,
        m.port,
        0,
        0,
    );
    if rc != 0 {
        return;
    }
    let size = u32::from_le_bytes(buf[4..8].try_into().unwrap_or([0; 4])) as i64;
    let cb = m.callout.load(Ordering::Acquire);
    if cb != 0 {
        let f: Callout = unsafe { std::mem::transmute(cb) };
        f(p, buf.as_mut_ptr(), size, m.info.load(Ordering::Acquire) as *mut std::ffi::c_void);
    }
}

pub(super) unsafe extern "C" fn cf_mach_port_create_run_loop_source(_a: CFTypeRef, port: CFTypeRef, order: i64) -> CFTypeRef {
    let src = super::runloop::source_with_perform(port as *mut std::ffi::c_void, source_perform, order);
    let mach = obj(port).map(|m| m.port).unwrap_or(0);
    let src_addr = src as usize;
    std::thread::spawn(move || { crate::frameworks::tsd::ensure();
        let rl = unsafe { super::runloop::cf_run_loop_get_main() };
        loop {
            if mach == 0 || !ipc::wait_notify(mach, 1000) {
                continue;
            }
            unsafe { super::runloop::cf_run_loop_source_signal(src_addr as CFTypeRef) };
            unsafe { super::runloop::cf_run_loop_wake_up(rl) };
        }
    });
    src
}

pub(super) fn lookup(name: &str) -> Option<u64> {
    Some(match name {
        "CFMachPortGetTypeID" => cf_mach_port_get_type_id as u64,
        "CFMachPortCreate" => cf_mach_port_create as u64,
        "CFMachPortCreateWithPort" => cf_mach_port_create_with_port as u64,
        "CFMachPortGetPort" => cf_mach_port_get_port as u64,
        "CFMachPortInvalidate" => cf_mach_port_invalidate as u64,
        "CFMachPortCreateRunLoopSource" => cf_mach_port_create_run_loop_source as u64,
        _ => return None,
    })
}

pub(super) fn destroy(p: CFTypeRef) {
    unsafe { drop(Box::from_raw(p as *mut MachObj)) };
}
