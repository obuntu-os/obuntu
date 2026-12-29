//! `CFMachPort`: a port whose messages a run loop brings.

use crate::cf::{CfExtHeader, CF_EXT_MAGIC, KIND_MACH_PORT};
use crate::mach_ipc::{mach_msg, mach_port_allocate, mach_port_destruct, MachMsgHeader, MACH_MSG_SUCCESS, MACH_RCV_TOO_LARGE};
use crate::mach_ipc_broker::{MACH_RCV_LARGE, MACH_RCV_MSG, MACH_RCV_TIMEOUT};
use crate::runloop::locked;
use crate::runloop_items::{callout, cf_runloop_source_invalidate, source_of_port, Context, SIMPLE};
use crate::sysctl::{cf_release, cf_retain};
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

/// This task, by its name in itself.
const SELF: u32 = 1;

#[repr(C)]
pub(crate) struct CfMachPortObj {
    hdr: CfExtHeader,
    port: u32,
    /// Whether the port was made for this, and goes with it.
    is_ours: bool,
    code: usize,
    context: Context<5>,
    is_over: AtomicBool,
    at_end: AtomicUsize,
    source: AtomicUsize,
}
/// All that are valid: there is one for each port.
static ALL: Mutex<Vec<(u32, usize)>> = Mutex::new(Vec::new());

impl Drop for CfMachPortObj {
    fn drop(&mut self) {
        // One that is valid still has its place in the list, but no source: that would keep it.
        locked(&ALL).retain(|p| p.0 != self.port);
        if self.is_ours && !self.is_over.load(Ordering::Acquire) {
            mach_port_destruct(SELF, self.port, -1, 0);
        }
    }
}
fn at<'a>(p: *const c_void) -> Option<&'a CfMachPortObj> {
    if !crate::sysctl::is_valid_ptr(p) {
        return None;
    }
    // SAFETY: an object, and it says itself of what kind.
    let m = unsafe { &*p.cast::<CfMachPortObj>() };
    (m.hdr.magic == CF_EXT_MAGIC && m.hdr.kind == KIND_MACH_PORT).then_some(m)
}
fn new(port: u32, is_ours: bool, code: *const c_void, context: *const c_void) -> *mut c_void {
    let m = Box::into_raw(Box::new(CfMachPortObj {
        hdr: CfExtHeader { magic: CF_EXT_MAGIC, mutable: 0, kind: KIND_MACH_PORT, refcount: AtomicUsize::new(1) },
        port,
        is_ours,
        code: code as usize,
        context: Context::new(context, SIMPLE),
        is_over: AtomicBool::new(false),
        at_end: AtomicUsize::new(0),
        source: AtomicUsize::new(0),
    }));
    locked(&ALL).push((port, m as usize));
    m.cast()
}
fn say(to: *mut bool, v: bool) {
    if !to.is_null() {
        // SAFETY: a place the caller gives.
        unsafe { *to = v };
    }
}
pub extern "C" fn cf_mach_port_create(_alloc: *const c_void, code: *const c_void, context: *const c_void, free_info: *mut bool) -> *mut c_void {
    const RECEIVE: u32 = 1;
    let mut port = 0;
    say(free_info, true);
    if mach_port_allocate(SELF, RECEIVE, &mut port) != 0 {
        return std::ptr::null_mut();
    }
    let _ = crate::mach_ipc::mach_port_insert_right(SELF, port, port, crate::mach_ipc_broker::MACH_MSG_TYPE_MAKE_SEND);
    say(free_info, false);
    new(port, true, code, context)
}
pub extern "C" fn cf_mach_port_create_with_port(_alloc: *const c_void, port: u32, code: *const c_void, context: *const c_void, free_info: *mut bool) -> *mut c_void {
    let had = locked(&ALL).iter().find(|p| p.0 == port).map(|p| cf_retain(p.1 as *mut c_void));
    // The app's value is not used when there is one for this port already.
    say(free_info, had.is_some());
    had.unwrap_or_else(|| new(port, false, code, context))
}
pub extern "C" fn cf_mach_port_get_port(p: *const c_void) -> u32 {
    at(p).map_or(0, |m| m.port)
}
pub extern "C" fn cf_mach_port_is_valid(p: *const c_void) -> bool {
    at(p).is_some_and(|m| !m.is_over.load(Ordering::Acquire))
}
/// Whether a run loop has a port's messages, or none if the port has ended.
pub fn cf_mach_port_is_heard(p: *const c_void) -> Option<bool> {
    let m = at(p).filter(|m| !m.is_over.load(Ordering::Acquire))?;
    Some(m.source.load(Ordering::Acquire) != 0)
}
extern "C" fn context(p: *const c_void, to: *mut c_void) {
    if let Some(m) = at(p) {
        m.context.write(to, SIMPLE);
    }
}
extern "C" fn at_end(p: *const c_void) -> usize {
    at(p).map_or(0, |m| m.at_end.load(Ordering::Acquire))
}
extern "C" fn set_at_end(p: *mut c_void, f: usize) {
    let Some(m) = at(p) else { return };
    if f != 0 && m.is_over.load(Ordering::Acquire) {
        callout(f, &[p as usize, m.context.info()]);
        return;
    }
    m.at_end.store(f, Ordering::Release);
}
pub extern "C" fn cf_mach_port_invalidate(p: *mut c_void) {
    let Some(m) = at(p) else { return };
    if m.is_over.swap(true, Ordering::AcqRel) {
        return;
    }
    cf_retain(p);
    locked(&ALL).retain(|x| x.1 != p as usize);
    callout(m.at_end.swap(0, Ordering::AcqRel), &[p as usize, m.context.info()]);
    let s = m.source.swap(0, Ordering::AcqRel) as *mut c_void;
    if !s.is_null() {
        cf_runloop_source_invalidate(s);
        cf_release(s);
    }
    m.context.let_go();
    if m.is_ours {
        mach_port_destruct(SELF, m.port, -1, 0);
    }
    cf_release(p);
}
pub extern "C" fn cf_mach_port_create_runloop_source(_alloc: *const c_void, p: *mut c_void, order: isize) -> *mut c_void {
    let Some(m) = at(p).filter(|m| !m.is_over.load(Ordering::Acquire)) else { return std::ptr::null_mut() };
    let had = m.source.load(Ordering::Acquire);
    let s = if had != 0 { had as *mut c_void } else { source_of_port(p, order) };
    m.source.store(s as usize, Ordering::Release);
    // One use is the port's, and one the caller's.
    cf_retain(s)
}

/// Whether there may be a message, which its descriptor tells without asking the broker.
fn may_have_message(port: u32) -> bool {
    use crate::cf_fd::{poll, PollFd, POLLIN};
    let Some(fd) = crate::mach_ipc::mach_port_evfd(port) else { return true };
    let mut p = PollFd { fd, events: POLLIN, revents: 0 };
    // SAFETY: one descriptor, looked at without waiting.
    unsafe { poll(&mut p, 1, 0) != 0 }
}
/// Takes the next message of a port, if there is one.
pub(crate) fn message(port: u32) -> Option<Vec<u8>> {
    if port == 0 || !may_have_message(port) {
        return None;
    }
    const USUAL: usize = 4096;
    const MOST: usize = 4 << 20;
    let mut b = vec![0u8; USUAL];
    let size = |b: &[u8]| u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as usize;
    let get = |b: &mut Vec<u8>, how| mach_msg(b.as_mut_ptr() as *mut MachMsgHeader, MACH_RCV_MSG | MACH_RCV_TIMEOUT | how, 0, b.len() as u32, port, 0, 0);
    match get(&mut b, MACH_RCV_LARGE) {
        MACH_MSG_SUCCESS => {}
        MACH_RCV_TOO_LARGE if (USUAL..=MOST).contains(&size(&b)) => {
            const TRAILER: usize = 64;
            b.resize(size(&b) + TRAILER, 0);
            if get(&mut b, 0) != MACH_MSG_SUCCESS {
                return None;
            }
        }
        _ => return None,
    }
    let n = size(&b).clamp(size_of::<MachMsgHeader>(), b.len());
    b.truncate(n);
    Some(b)
}
/// Has a port's owner told of its next message; false if there is none.
pub(crate) fn receive(p: *mut c_void) -> bool {
    let Some(m) = at(p).filter(|m| !m.is_over.load(Ordering::Acquire)) else { return false };
    let Some(mut b) = message(m.port) else { return false };
    callout(m.code, &[p as usize, b.as_mut_ptr() as usize, b.len(), m.context.info()]);
    true
}

pub(crate) fn register(syms: &mut HashMap<&'static str, usize>) {
    for (name, f) in [
        ("_CFMachPortCreate", cf_mach_port_create as *const ()),
        ("_CFMachPortCreateWithPort", cf_mach_port_create_with_port as *const ()),
        ("_CFMachPortGetPort", cf_mach_port_get_port as *const ()),
        ("_CFMachPortIsValid", cf_mach_port_is_valid as *const ()),
        ("_CFMachPortGetContext", context as *const ()),
        ("_CFMachPortGetInvalidationCallBack", at_end as *const ()),
        ("_CFMachPortSetInvalidationCallBack", set_at_end as *const ()),
        ("_CFMachPortInvalidate", cf_mach_port_invalidate as *const ()),
        ("_CFMachPortCreateRunLoopSource", cf_mach_port_create_runloop_source as *const ()),
    ] {
        syms.insert(name, f as usize);
    }
}
