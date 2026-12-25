//! Mach ports, cross-process IPC message queues (`AF_UNIX` + `SCM_RIGHTS` + `eventfd` + `memfd`
//! via `mach_ipc_broker`), `mach_absolute_time`, and Mach VM traps.

use crate::mach_ipc_broker::{self, BrokerClient, IPC_NAME_BASE};
use std::ffi::{c_char, c_void, CStr};
use std::sync::OnceLock;

pub const KERN_SUCCESS: i32 = mach_ipc_broker::KERN_SUCCESS;
pub const KERN_INVALID_NAME: i32 = mach_ipc_broker::KERN_INVALID_NAME;
pub const KERN_INVALID_ARGUMENT: i32 = mach_ipc_broker::KERN_INVALID_ARGUMENT;
pub const MACH_MSG_SUCCESS: i32 = mach_ipc_broker::MACH_MSG_SUCCESS;
pub const MACH_SEND_TIMED_OUT: i32 = mach_ipc_broker::MACH_SEND_TIMED_OUT;
pub const MACH_RCV_INVALID_NAME: i32 = mach_ipc_broker::MACH_RCV_INVALID_NAME;
pub const MACH_RCV_TIMED_OUT: i32 = mach_ipc_broker::MACH_RCV_TIMED_OUT;
pub const MACH_RCV_TOO_LARGE: i32 = mach_ipc_broker::MACH_RCV_TOO_LARGE;

const MACH_SEND_MSG: u32 = mach_ipc_broker::MACH_SEND_MSG;

extern "C" {
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> i32;
}

static BROKER_CLIENT: OnceLock<Option<BrokerClient>> = OnceLock::new();

pub(crate) fn default_broker() -> Option<&'static BrokerClient> {
    BROKER_CLIENT.get_or_init(BrokerClient::connect_default).as_ref()
}

fn broker() -> Option<&'static BrokerClient> {
    default_broker()
}

pub extern "C" fn mach_task_self() -> u32 { 1 }
pub extern "C" fn task_self_trap() -> u32 { 1 }
/// Each thread's name is its number at the system, which no other has while it lives, in a range
/// that the names of ports are never in. Apps know the owner of a lock by it.
const THREADS: u32 = 0x2000_0000;
const MOST_THREADS: u32 = 1 << 22;
pub fn thread_port(tid: u32) -> u32 {
    THREADS + tid
}
/// The number of the thread that a name is of.
pub fn thread_of_port(port: u32) -> Option<u32> {
    port.checked_sub(THREADS).filter(|t| *t < MOST_THREADS)
}
pub extern "C" fn mach_thread_self() -> u32 {
    unsafe extern "C" {
        fn gettid() -> i32;
    }
    thread_port(unsafe { gettid() } as u32)
}
/// Names that are always there, and are not kept or let go of.
fn is_fixed(name: u32) -> bool {
    name <= 4 || thread_of_port(name).is_some()
}
pub extern "C" fn mach_host_self() -> u32 { 3 }

pub extern "C" fn mach_reply_port() -> u32 {
    let mut name = 0u32;
    mach_port_allocate(1, 1, &mut name);
    name
}

thread_local! {
    static MIG_REPLY_PORT: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

pub extern "C" fn mig_get_reply_port() -> u32 {
    MIG_REPLY_PORT.with(|cell| {
        let cur = cell.get();
        if cur != 0 {
            cur
        } else {
            let p = mach_reply_port();
            cell.set(p);
            p
        }
    })
}

pub extern "C" fn mig_put_reply_port(_port: u32) {}

pub extern "C" fn mig_dealloc_reply_port(port: u32) {
    MIG_REPLY_PORT.with(|cell| {
        if cell.get() == port {
            cell.set(0);
        }
    });
    if port != 0 {
        let _ = mach_port_deallocate(1, port);
    }
}

pub extern "C" fn mach_port_allocate(_task: u32, right: u32, name_out: *mut u32) -> i32 {
    if name_out.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    let Some(b) = broker() else {
        return mach_ipc_broker::KERN_FAILURE;
    };
    match b.port_allocate_right(right) {
        Ok(name) => {
            unsafe { *name_out = name; }
            KERN_SUCCESS
        }
        Err(rc) => rc,
    }
}

pub extern "C" fn mach_port_deallocate(_task: u32, name: u32) -> i32 {
    if is_fixed(name) {
        return KERN_SUCCESS;
    }
    broker().map(|b| b.port_deallocate(name)).unwrap_or(KERN_SUCCESS)
}

pub extern "C" fn mach_port_destroy(_task: u32, name: u32) -> i32 {
    if is_fixed(name) {
        return KERN_SUCCESS;
    }
    broker().map(|b| b.port_destroy(name)).unwrap_or(KERN_SUCCESS)
}

pub fn mach_port_evfd(name: u32) -> Option<i32> {
    broker()?.port_evfd(name)
}

/// Return a `CLOEXEC`-duplicated `eventfd` for `local_name` (caller owns and must `close()` it).
pub fn mach_port_eventfd(local_name: u32) -> Option<i32> {
    broker()?.port_eventfd(local_name)
}

/// Non-destructively peek whether `local_name` (receive right or port set) has a queued Mach
/// message; returns the ready task-local receive port name, or `0` if empty.
pub fn mach_port_ready_name(local_name: u32) -> u32 {
    if is_fixed(local_name) {
        return 0;
    }
    broker().map(|b| b.peek_ready_port(local_name)).unwrap_or(0)
}

/// Returns `true` if `name` is a broker-allocated Mach IPC port (not a local kernel pseudo-port).
pub fn is_allocated_ipc_port(name: u32) -> bool {
    name >= IPC_NAME_BASE && name != u32::MAX
}

/// Prefix of XNU `mach_port_options_t` (`flags` + `mach_port_limits_t`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MachPortOptions {
    pub flags: u32,
    pub mpl_qlimit: u32,
}

pub extern "C" fn mach_port_construct(
    _task: u32,
    options: *const c_void,
    _context: u64,
    name_out: *mut u32,
) -> i32 {
    if name_out.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    let Some(b) = broker() else {
        return mach_ipc_broker::KERN_FAILURE;
    };
    let (flags, qlimit) = if !options.is_null() {
        let opt = unsafe { *(options as *const MachPortOptions) };
        (opt.flags, opt.mpl_qlimit)
    } else {
        (0, 0)
    };
    match b.port_construct(flags, qlimit) {
        Ok(name) => {
            unsafe { *name_out = name; }
            KERN_SUCCESS
        }
        Err(rc) => rc,
    }
}

pub extern "C" fn mach_port_destruct(
    _task: u32,
    name: u32,
    srdelta: i32,
    _guard: u64,
) -> i32 {
    if is_fixed(name) {
        return KERN_SUCCESS;
    }
    broker().map(|b| b.port_destruct(name, srdelta)).unwrap_or(KERN_SUCCESS)
}

pub extern "C" fn mach_port_mod_refs(_task: u32, name: u32, right: u32, delta: i32) -> i32 {
    if is_fixed(name) {
        return KERN_SUCCESS;
    }
    broker().map(|b| b.port_mod_refs(name, right, delta)).unwrap_or(KERN_SUCCESS)
}

pub extern "C" fn mach_port_insert_right(_task: u32, name: u32, poly: u32, poly_poly: u32) -> i32 {
    if is_fixed(name) {
        return KERN_SUCCESS;
    }
    broker().map(|b| b.port_insert_right(name, poly, poly_poly)).unwrap_or(KERN_SUCCESS)
}

pub extern "C" fn mach_port_insert_member(_task: u32, member: u32, pset: u32) -> i32 {
    if is_fixed(member) || is_fixed(pset) {
        return KERN_INVALID_NAME;
    }
    broker().map(|b| b.port_insert_member(member, pset)).unwrap_or(mach_ipc_broker::KERN_FAILURE)
}

pub extern "C" fn mach_port_extract_member(_task: u32, member: u32, pset: u32) -> i32 {
    if is_fixed(member) || is_fixed(pset) {
        return KERN_INVALID_NAME;
    }
    broker().map(|b| b.port_extract_member(member, pset)).unwrap_or(mach_ipc_broker::KERN_FAILURE)
}

pub extern "C" fn mach_port_move_member(_task: u32, member: u32, pset: u32) -> i32 {
    if is_fixed(member) {
        return KERN_INVALID_NAME;
    }
    broker().map(|b| b.port_move_member(member, pset)).unwrap_or(mach_ipc_broker::KERN_FAILURE)
}

pub extern "C" fn fileport_makeport(fd: std::ffi::c_int, port_out: *mut u32) -> std::ffi::c_int {
    if port_out.is_null() {
        unsafe { *crate::darwin_error() = 22; } // EINVAL
        return -1;
    }
    if fd < 0 {
        unsafe { *crate::darwin_error() = 9; } // EBADF
        return -1;
    }
    let Some(b) = broker() else {
        unsafe { *crate::darwin_error() = 9; } // EBADF
        return -1;
    };
    match b.make_fileport(fd) {
        Ok(port) => {
            unsafe { *port_out = port; }
            0
        }
        Err(_) => {
            unsafe { *crate::darwin_error() = 9; } // EBADF
            -1
        }
    }
}

pub extern "C" fn fileport_makefd(port: u32) -> std::ffi::c_int {
    if is_fixed(port) {
        unsafe { *crate::darwin_error() = 9; } // EBADF
        return -1;
    }
    let Some(b) = broker() else {
        unsafe { *crate::darwin_error() = 9; } // EBADF
        return -1;
    };
    match b.get_fileport(port) {
        Ok(fd) => fd,
        Err(_) => {
            unsafe { *crate::darwin_error() = 9; } // EBADF
            -1
        }
    }
}

pub extern "C" fn mach_port_extract_right(
    _task: u32,
    name: u32,
    msgt_name: u32,
    poly_out: *mut u32,
    poly_type_out: *mut u32,
) -> i32 {
    let Some(b) = broker() else {
        if !poly_out.is_null() { unsafe { *poly_out = name; } }
        if !poly_type_out.is_null() { unsafe { *poly_type_out = 17; } }
        return KERN_SUCCESS;
    };
    match b.port_extract_right(name, msgt_name) {
        Ok((poly, ty)) => {
            if !poly_out.is_null() { unsafe { *poly_out = poly; } }
            if !poly_type_out.is_null() { unsafe { *poly_type_out = ty; } }
            KERN_SUCCESS
        }
        Err(rc) => rc,
    }
}

/// `mach_port_request_notification(task, name, msgid, sync, notify, notify_poly, &previous)`:
/// `MACH_NOTIFY_NO_SENDERS` (on a receive right) and `MACH_NOTIFY_DEAD_NAME` (on a send
/// right) are delivered by the broker as kernel notification messages to `notify`.
pub extern "C" fn mach_port_request_notification(
    _task: u32,
    name: u32,
    msgid: i32,
    sync: u32,
    notify: u32,
    _notify_poly: u32,
    previous_out: *mut u32,
) -> i32 {
    let Some(b) = broker() else {
        return mach_ipc_broker::KERN_FAILURE;
    };
    let (rc, previous) = b.port_request_notification(name, msgid, sync, notify);
    if !previous_out.is_null() {
        unsafe { *previous_out = previous; }
    }
    rc
}

pub extern "C" fn task_get_special_port(_task: u32, which: i32, port_out: *mut u32) -> i32 {
    if !port_out.is_null() {
        unsafe { *port_out = if which == 4 { BOOTSTRAP_PORT } else { 1 }; }
    }
    KERN_SUCCESS
}

pub extern "C" fn task_set_special_port(_task: u32, _which: i32, _port: u32) -> i32 {
    KERN_SUCCESS
}

pub static BOOTSTRAP_PORT: u32 = 4;

pub extern "C" fn bootstrap_check_in(_bp: u32, name: *const c_char, sp_out: *mut u32) -> i32 {
    if name.is_null() || sp_out.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    let Some(b) = broker() else {
        return mach_ipc_broker::KERN_FAILURE;
    };
    let sname = unsafe { CStr::from_ptr(name).to_string_lossy() };
    match b.bootstrap_check_in(&sname) {
        Ok(port) => {
            unsafe { *sp_out = port; }
            KERN_SUCCESS
        }
        Err(rc) => rc,
    }
}

pub extern "C" fn bootstrap_look_up(_bp: u32, name: *const c_char, sp_out: *mut u32) -> i32 {
    if name.is_null() || sp_out.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    let Some(b) = broker() else {
        return mach_ipc_broker::BOOTSTRAP_UNKNOWN_SERVICE;
    };
    let sname = unsafe { CStr::from_ptr(name).to_string_lossy() };
    match b.bootstrap_look_up(&sname) {
        Ok(port) => {
            unsafe { *sp_out = port; }
            KERN_SUCCESS
        }
        Err(rc) => {
            unsafe { *sp_out = 0; }
            rc
        }
    }
}

pub extern "C" fn bootstrap_register(_bp: u32, name: *const c_char, sp: u32) -> i32 {
    if name.is_null() || sp == 0 {
        return KERN_INVALID_ARGUMENT;
    }
    let Some(b) = broker() else {
        return mach_ipc_broker::KERN_FAILURE;
    };
    let sname = unsafe { CStr::from_ptr(name).to_string_lossy() };
    b.bootstrap_register(&sname, sp)
}

pub extern "C" fn mach_port_peek(
    _task: u32,
    name: u32,
    _trailer_type: u32,
    req_seqno: *mut u32,
    msg_size: *mut u32,
    msg_id: *mut i32,
    _trailer_info: *mut u8,
    trailer_size: *mut u32,
) -> i32 {
    if let Some((sz, id)) = broker().and_then(|b| b.port_peek(name)) {
        if !req_seqno.is_null() { unsafe { *req_seqno = 0; } }
        if !msg_size.is_null() { unsafe { *msg_size = sz; } }
        if !msg_id.is_null() { unsafe { *msg_id = id; } }
        if !trailer_size.is_null() { unsafe { *trailer_size = 0; } }
        return KERN_SUCCESS;
    }
    mach_ipc_broker::KERN_FAILURE
}

pub extern "C" fn mach_port_get_refs(_task: u32, name: u32, right: u32, refs_out: *mut u32) -> i32 {
    if !refs_out.is_null() {
        let refs = broker().map(|b| b.port_get_refs(name, right)).unwrap_or(1);
        unsafe { *refs_out = refs; }
    }
    KERN_SUCCESS
}

pub extern "C" fn mach_port_type(_task: u32, name: u32, ptype_out: *mut u32) -> i32 {
    if !ptype_out.is_null() {
        let ptype = broker().map(|b| b.port_type(name)).unwrap_or(0);
        unsafe { *ptype_out = ptype; }
    }
    KERN_SUCCESS
}

pub extern "C" fn mach_port_get_attributes(
    _task: u32,
    _name: u32,
    _flavor: i32,
    info_out: *mut u32,
    count_inout: *mut u32,
) -> i32 {
    if !info_out.is_null() && !count_inout.is_null() {
        let n = unsafe { (*count_inout as usize).min(16) };
        for i in 0..n {
            unsafe { *info_out.add(i) = 0; }
        }
    }
    KERN_SUCCESS
}

pub extern "C" fn mach_port_set_attributes(
    _task: u32,
    name: u32,
    flavor: i32,
    info: *const c_void,
    count: u32,
) -> i32 {
    // MACH_PORT_LIMITS_INFO = 1 -> mach_port_limits_t { uint32_t mpl_qlimit; }
    if flavor == 1 && !info.is_null() && count >= 1 && name > 4 {
        let qlimit = unsafe { *(info as *const u32) };
        if let Some(b) = broker() {
            return b.port_set_qlimit(name, qlimit);
        }
    }
    KERN_SUCCESS
}

pub extern "C" fn mach_msg_destroy(_msg: *mut MachMsgHeader) {}

pub extern "C" fn mach_msg_send(msg: *mut MachMsgHeader) -> i32 {
    if msg.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    let sz = unsafe { (*msg).msgh_size };
    mach_msg(msg, MACH_SEND_MSG, sz, 0, 0, 0, 0)
}

pub extern "C" fn mach_error_string(err: i32) -> *const c_char {
    if err == 0 {
        b"(os/kern) successful\0".as_ptr() as *const c_char
    } else {
        b"(os/kern) failure\0".as_ptr() as *const c_char
    }
}

#[repr(C)]
pub struct MachMsgHeader {
    pub msgh_bits: u32,
    pub msgh_size: u32,
    pub msgh_remote_port: u32,
    pub msgh_local_port: u32,
    pub msgh_voucher_port: u32,
    pub msgh_id: i32,
}

pub extern "C" fn mach_msg(
    msg: *mut MachMsgHeader,
    option: u32,
    send_size: u32,
    rcv_size: u32,
    rcv_name: u32,
    timeout: u32,
    _notify: u32,
) -> i32 {
    let Some(b) = broker() else {
        return mach_ipc_broker::MACH_SEND_INVALID_DEST;
    };
    b.mach_msg(msg as *mut u8, option, send_size, rcv_size, rcv_name, timeout)
}

#[repr(C)]
pub struct MachTimebaseInfo {
    pub numer: u32,
    pub denom: u32,
}

pub extern "C" fn mach_timebase_info(info: *mut MachTimebaseInfo) -> i32 {
    if info.is_null() {
        return KERN_INVALID_ARGUMENT;
    }
    unsafe {
        (*info).numer = 1;
        (*info).denom = 1;
    }
    KERN_SUCCESS
}

/// Sleeps until the clock shows a time.
pub extern "C" fn mach_wait_until(when: u64) -> i32 {
    while let Some(left) = when.checked_sub(mach_absolute_time()).filter(|&n| n > 0) {
        std::thread::sleep(std::time::Duration::from_nanos(left));
    }
    KERN_SUCCESS
}
pub extern "C" fn mach_absolute_time() -> u64 {
    #[repr(C)]
    struct Timespec {
        tv_sec: i64,
        tv_nsec: i64,
    }
    unsafe extern "C" {
        fn clock_gettime(clk_id: i32, tp: *mut c_void) -> i32;
    }
    let mut ts = Timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe {
        clock_gettime(1, &mut ts as *mut Timespec as *mut c_void); // CLOCK_MONOTONIC: shared across processes, never 0!
    }
    ((ts.tv_sec.max(0) as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(ts.tv_nsec.max(0) as u64))
        .max(1)
}

pub extern "C" fn mach_vm_allocate(_task: u32, address: *mut u64, size: u64, flags: i32) -> i32 {
    if address.is_null() || size == 0 {
        return KERN_INVALID_ARGUMENT;
    }
    let hint = if (flags & 1) != 0 {
        std::ptr::null_mut()
    } else {
        unsafe { *address as *mut c_void }
    };
    let p = unsafe { mmap(hint, size as usize, 3, 0x22, -1, 0) };
    if p as isize == -1 {
        return KERN_INVALID_ARGUMENT;
    }
    unsafe { *address = p as u64; }
    KERN_SUCCESS
}

pub extern "C" fn mach_vm_deallocate(_task: u32, address: u64, size: u64) -> i32 {
    if address == 0 || size == 0 {
        return KERN_SUCCESS;
    }
    crate::mach_sys::untrack_mapped_shm_region(address, size);
    unsafe { munmap(address as *mut c_void, size as usize); }
    KERN_SUCCESS
}
