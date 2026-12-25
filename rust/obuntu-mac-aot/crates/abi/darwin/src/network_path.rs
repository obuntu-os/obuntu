//! Network.framework path monitoring (`nw_path_monitor_*`, `nw_path_*`, `nw_interface_*`)
//! backed by the Linux routing tables.
//!
//! A path is "satisfied" when a default route (IPv4 or IPv6) goes through an interface that
//! is up; its interfaces are those default-route interfaces, typed from `/sys/class/net`
//! (Wi-Fi, wired Ethernet, cellular/WWAN, loopback, other). Like Apple's, a monitor delivers
//! its first path asynchronously on its queue after `nw_path_monitor_start`, then again
//! whenever the path changes: a netlink listener (links, addresses, routes) re-evaluates
//! it. `nw_path_monitor_cancel` stops the listener and runs the cancel handler on the queue.

use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void, CString};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const PATH_MAGIC: u64 = 0x4e57_5041_5448_0002; // "NWPATH"
const IFACE_MAGIC: u64 = 0x4e57_4946_4143_0002; // "NWIFAC"
const MONITOR_MAGIC: u64 = 0x4e57_4d4f_4e00_0002; // "NWMON"

// nw_path_status_t
const STATUS_SATISFIED: c_int = 1;
const STATUS_UNSATISFIED: c_int = 2;
// nw_interface_type_t
const IF_OTHER: c_int = 0;
const IF_WIFI: c_int = 1;
const IF_CELLULAR: c_int = 2;
const IF_WIRED: c_int = 3;
const IF_LOOPBACK: c_int = 4;

/// Every nw object starts with its magic and reference count.
#[repr(C)]
struct Header {
    magic: u64,
    refs: AtomicUsize,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct IfaceInfo {
    name: String,
    index: u32,
    kind: c_int,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct PathInfo {
    status: c_int,
    interfaces: Vec<IfaceInfo>,
    has_ipv4: bool,
    has_ipv6: bool,
    has_dns: bool,
}

#[repr(C)]
struct NwPath {
    hdr: Header,
    info: PathInfo,
    /// `nw_interface_t` objects for `interfaces`, owned by the path.
    iface_objs: Vec<*mut NwInterface>,
}

#[repr(C)]
struct NwInterface {
    hdr: Header,
    info: IfaceInfo,
    name: CString,
}

struct MonitorState {
    queue: usize,
    update: usize,
    cancel: usize,
    started: bool,
    cancelled: bool,
    last: Option<PathInfo>,
}

#[repr(C)]
struct NwMonitor {
    hdr: Header,
    required: Option<c_int>,
    prohibited: Mutex<Vec<c_int>>,
    state: Mutex<MonitorState>,
    stop: Arc<AtomicBool>,
}

fn header(obj: *const c_void) -> Option<&'static Header> {
    if (obj as usize) < 0x1000 || (obj as usize) & 7 != 0 {
        return None;
    }
    let h = unsafe { &*(obj as *const Header) };
    matches!(h.magic, PATH_MAGIC | IFACE_MAGIC | MONITOR_MAGIC).then_some(h)
}

fn as_path(obj: *const c_void) -> Option<&'static NwPath> {
    header(obj).filter(|h| h.magic == PATH_MAGIC).map(|_| unsafe { &*(obj as *const NwPath) })
}

fn as_iface(obj: *const c_void) -> Option<&'static NwInterface> {
    header(obj).filter(|h| h.magic == IFACE_MAGIC).map(|_| unsafe { &*(obj as *const NwInterface) })
}

fn as_monitor(obj: *const c_void) -> Option<&'static NwMonitor> {
    header(obj).filter(|h| h.magic == MONITOR_MAGIC).map(|_| unsafe { &*(obj as *const NwMonitor) })
}

// --- Linux state ---

fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn iface_kind(name: &str) -> c_int {
    let base = format!("/sys/class/net/{name}");
    let arphrd: u32 = read(&format!("{base}/type")).trim().parse().unwrap_or(0);
    if arphrd == 772 {
        return IF_LOOPBACK;
    }
    if std::path::Path::new(&format!("{base}/wireless")).exists() || std::path::Path::new(&format!("{base}/phy80211")).exists() {
        return IF_WIFI;
    }
    let devtype = read(&format!("{base}/uevent"))
        .lines()
        .find_map(|l| l.strip_prefix("DEVTYPE=").map(str::to_owned))
        .unwrap_or_default();
    if devtype == "wwan" || arphrd == 519 || arphrd == 530 {
        return IF_CELLULAR;
    }
    if arphrd == 1 && devtype.is_empty() && std::path::Path::new(&format!("{base}/device")).exists() {
        return IF_WIRED;
    }
    IF_OTHER
}

fn iface_up(name: &str) -> bool {
    let flags = u32::from_str_radix(read(&format!("/sys/class/net/{name}/flags")).trim().trim_start_matches("0x"), 16).unwrap_or(0);
    let carrier = read(&format!("/sys/class/net/{name}/carrier")).trim() == "1";
    flags & 1 != 0 && carrier // IFF_UP and a carrier
}

fn iface_index(name: &str) -> u32 {
    read(&format!("/sys/class/net/{name}/ifindex")).trim().parse().unwrap_or(0)
}

/// Interfaces carrying an IPv4 / IPv6 default route.
fn default_route_ifaces() -> (Vec<String>, Vec<String>) {
    let v4 = read("/proc/net/route")
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let flags = u32::from_str_radix(f.get(3)?, 16).ok()?;
            (f.get(1)? == &"00000000" && f.get(7)? == &"00000000" && flags & 1 != 0).then(|| f[0].to_owned())
        })
        .collect();
    let v6 = read("/proc/net/ipv6_route")
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let flags = u32::from_str_radix(f.get(8)?, 16).ok()?;
            // ::/0 that is up (RTF_UP) and not a reject route (RTF_REJECT).
            (f.first()?.chars().all(|c| c == '0') && f.get(1)? == &"00" && flags & 1 != 0 && flags & 0x200 == 0)
                .then(|| f.get(9).map(|s| (*s).to_owned()))
                .flatten()
        })
        .filter(|n| n != "lo")
        .collect();
    (v4, v6)
}

fn has_dns() -> bool {
    read("/etc/resolv.conf").lines().any(|l| l.trim_start().starts_with("nameserver"))
}

fn current_path(required: Option<c_int>, prohibited: &[c_int]) -> PathInfo {
    let (v4, v6) = default_route_ifaces();
    let mut names: Vec<String> = Vec::new();
    for n in v4.iter().chain(v6.iter()) {
        if !names.contains(n) {
            names.push(n.clone());
        }
    }
    let interfaces: Vec<IfaceInfo> = names
        .iter()
        .filter(|n| iface_up(n))
        .map(|n| IfaceInfo { name: n.clone(), index: iface_index(n), kind: iface_kind(n) })
        .filter(|i| required.is_none_or(|r| i.kind == r) && !prohibited.contains(&i.kind))
        .collect();
    let usable = |list: &[String]| list.iter().any(|n| interfaces.iter().any(|i| &i.name == n));
    PathInfo {
        status: if interfaces.is_empty() { STATUS_UNSATISFIED } else { STATUS_SATISFIED },
        has_ipv4: usable(&v4),
        has_ipv6: usable(&v6),
        has_dns: !interfaces.is_empty() && has_dns(),
        interfaces,
    }
}

// --- objects ---

fn new_path(info: PathInfo) -> *mut NwPath {
    let iface_objs = info
        .interfaces
        .iter()
        .map(|i| {
            Box::into_raw(Box::new(NwInterface {
                hdr: Header { magic: IFACE_MAGIC, refs: AtomicUsize::new(1) },
                name: CString::new(i.name.clone()).unwrap_or_default(),
                info: i.clone(),
            }))
        })
        .collect();
    Box::into_raw(Box::new(NwPath { hdr: Header { magic: PATH_MAGIC, refs: AtomicUsize::new(1) }, info, iface_objs }))
}

/// `nw_retain`.
pub extern "C" fn darwin_nw_retain(obj: *mut c_void) -> *mut c_void {
    if let Some(h) = header(obj) {
        h.refs.fetch_add(1, Ordering::AcqRel);
    }
    obj
}

/// `nw_release`: frees the object with its last reference.
pub extern "C" fn darwin_nw_release(obj: *mut c_void) {
    let Some(h) = header(obj) else { return };
    if h.refs.fetch_sub(1, Ordering::AcqRel) != 1 {
        return;
    }
    unsafe {
        match h.magic {
            PATH_MAGIC => {
                let p = Box::from_raw(obj as *mut NwPath);
                for i in &p.iface_objs {
                    darwin_nw_release(*i as *mut c_void);
                }
                (*(obj as *mut Header)).magic = 0;
                drop(p);
            }
            IFACE_MAGIC => {
                (*(obj as *mut Header)).magic = 0;
                drop(Box::from_raw(obj as *mut NwInterface));
            }
            MONITOR_MAGIC => {
                let m = &*(obj as *const NwMonitor);
                m.stop.store(true, Ordering::Release);
                let st = m.state.lock().unwrap();
                for b in [st.update, st.cancel] {
                    if b != 0 {
                        crate::sync::block_release(b as *mut c_void);
                    }
                }
                if st.queue != 0 {
                    crate::sync::dispatch_release(st.queue as *mut c_void);
                }
                drop(st);
                (*(obj as *mut Header)).magic = 0;
                drop(Box::from_raw(obj as *mut NwMonitor));
            }
            _ => {}
        }
    }
}

// --- monitor ---

fn new_monitor(required: Option<c_int>) -> *mut c_void {
    Box::into_raw(Box::new(NwMonitor {
        hdr: Header { magic: MONITOR_MAGIC, refs: AtomicUsize::new(1) },
        required,
        prohibited: Mutex::new(Vec::new()),
        state: Mutex::new(MonitorState { queue: 0, update: 0, cancel: 0, started: false, cancelled: false, last: None }),
        stop: Arc::new(AtomicBool::new(false)),
    })) as *mut c_void
}

pub extern "C" fn darwin_nw_path_monitor_create() -> *mut c_void {
    new_monitor(None)
}

pub extern "C" fn darwin_nw_path_monitor_create_with_type(if_type: c_int) -> *mut c_void {
    new_monitor(Some(if_type))
}

pub extern "C" fn darwin_nw_path_monitor_prohibit_interface_type(mon: *mut c_void, if_type: c_int) {
    if let Some(m) = as_monitor(mon) {
        m.prohibited.lock().unwrap().push(if_type);
    }
}

pub extern "C" fn darwin_nw_path_monitor_set_queue(mon: *mut c_void, queue: *mut c_void) {
    let Some(m) = as_monitor(mon) else { return };
    if !queue.is_null() {
        crate::sync::dispatch_retain(queue);
    }
    let old = std::mem::replace(&mut m.state.lock().unwrap().queue, queue as usize);
    if old != 0 {
        crate::sync::dispatch_release(old as *mut c_void);
    }
}

fn set_block(slot: &mut usize, block: *mut c_void) {
    let copied = if block.is_null() { 0 } else { crate::sync::block_copy(block) as usize };
    let old = std::mem::replace(slot, copied);
    if old != 0 {
        crate::sync::block_release(old as *mut c_void);
    }
}

pub extern "C" fn darwin_nw_path_monitor_set_update_handler(mon: *mut c_void, handler: *mut c_void) {
    if let Some(m) = as_monitor(mon) {
        set_block(&mut m.state.lock().unwrap().update, handler);
    }
}

pub extern "C" fn darwin_nw_path_monitor_set_cancel_handler(mon: *mut c_void, handler: *mut c_void) {
    if let Some(m) = as_monitor(mon) {
        set_block(&mut m.state.lock().unwrap().cancel, handler);
    }
}

/// Apple block literal: `{ isa, flags, reserved, invoke, descriptor }`.
fn block_invoke_fn(block: usize) -> usize {
    if block < 0x1000 {
        return 0;
    }
    unsafe { *((block as *const usize).add(2)) }
}

struct Delivery {
    monitor: *mut c_void,
    path: *mut NwPath,
}

extern "C" fn deliver_update(ctx: *mut c_void) {
    let d = unsafe { Box::from_raw(ctx as *mut Delivery) };
    if let Some(m) = as_monitor(d.monitor) {
        let (cancelled, block) = {
            let st = m.state.lock().unwrap();
            (st.cancelled, st.update)
        };
        if !cancelled && block != 0 {
            let block = crate::sync::block_copy(block as *mut c_void);
            let invoke = block_invoke_fn(block as usize);
            if invoke != 0 {
                crate::guest_call::call_c(invoke, &[block as u64, d.path as u64]);
            }
            crate::sync::block_release(block);
        }
    }
    darwin_nw_release(d.path as *mut c_void);
    darwin_nw_release(d.monitor);
}

extern "C" fn deliver_cancel(ctx: *mut c_void) {
    let mon = ctx;
    if let Some(m) = as_monitor(mon) {
        let block = std::mem::take(&mut m.state.lock().unwrap().cancel);
        let invoke = block_invoke_fn(block);
        if invoke != 0 {
            crate::guest_call::call_c(invoke, &[block as u64]);
        }
        if block != 0 {
            crate::sync::block_release(block as *mut c_void);
        }
    }
    darwin_nw_release(mon);
}

fn queue_of(m: &NwMonitor) -> *mut c_void {
    match m.state.lock().unwrap().queue {
        0 => crate::sync::dispatch_get_global_queue(0, 0),
        q => q as *mut c_void,
    }
}

/// Re-evaluates the path and, when it changed (or on the first call), queues an update.
fn evaluate(mon: *mut c_void) {
    let Some(m) = as_monitor(mon) else { return };
    let prohibited = m.prohibited.lock().unwrap().clone();
    let info = current_path(m.required, &prohibited);
    {
        let mut st = m.state.lock().unwrap();
        if st.cancelled || st.last.as_ref() == Some(&info) {
            return;
        }
        st.last = Some(info.clone());
    }
    darwin_nw_retain(mon);
    let ctx = Box::into_raw(Box::new(Delivery { monitor: mon, path: new_path(info) }));
    crate::sync::dispatch_async_f(queue_of(m), ctx.cast(), deliver_update);
}

/// Opens a netlink socket subscribed to link, address and route changes.
fn route_change_socket() -> Option<c_int> {
    #[repr(C)]
    struct SockaddrNl {
        family: u16,
        pad: u16,
        pid: u32,
        groups: u32,
    }
    extern "C" {
        fn socket(domain: c_int, ty: c_int, proto: c_int) -> c_int;
        fn bind(fd: c_int, addr: *const u8, len: u32) -> c_int;
        fn close(fd: c_int) -> c_int;
    }
    const AF_NETLINK: c_int = 16;
    const SOCK_RAW: c_int = 3;
    const SOCK_CLOEXEC: c_int = 0o2000000;
    const NETLINK_ROUTE: c_int = 0;
    // RTMGRP_LINK | RTMGRP_IPV4_IFADDR | RTMGRP_IPV4_ROUTE | RTMGRP_IPV6_IFADDR | RTMGRP_IPV6_ROUTE
    let groups = 0x1 | 0x10 | 0x40 | 0x100 | 0x400;
    let fd = unsafe { socket(AF_NETLINK, SOCK_RAW | SOCK_CLOEXEC, NETLINK_ROUTE) };
    if fd < 0 {
        return None;
    }
    let addr = SockaddrNl { family: AF_NETLINK as u16, pad: 0, pid: 0, groups };
    if unsafe { bind(fd, &addr as *const SockaddrNl as *const u8, std::mem::size_of::<SockaddrNl>() as u32) } != 0 {
        unsafe { close(fd) };
        return None;
    }
    Some(fd)
}

/// Calls `f` after each change of the computer's networks, for as long as the program runs.
pub fn each_change(f: fn()) {
    extern "C" {
        fn recv(fd: c_int, buf: *mut c_void, n: usize, flags: c_int) -> isize;
    }
    let Some(fd) = route_change_socket() else { return };
    let mut buf = vec![0u8; 16384];
    loop {
        if unsafe { recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0) } <= 0 {
            // More at once than there was room for: it is looked at all the same.
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        const QUIET: c_int = 200;
        let mut p = crate::cf_fd::PollFd { fd, events: 1, revents: 0 };
        while unsafe { crate::cf_fd::poll(&mut p, 1, QUIET) } > 0 && unsafe { recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0) } > 0 {}
        f();
    }
}

/// Watches netlink until the monitor is cancelled or released, re-evaluating on changes.
fn watch(mon: usize, stop: Arc<AtomicBool>) {
    #[repr(C)]
    struct PollFd {
        fd: c_int,
        events: i16,
        revents: i16,
    }
    extern "C" {
        fn poll(fds: *mut PollFd, nfds: usize, timeout: c_int) -> c_int;
        fn read(fd: c_int, buf: *mut c_void, n: usize) -> isize;
        fn close(fd: c_int) -> c_int;
    }
    let Some(fd) = route_change_socket() else { return };
    let mut buf = vec![0u8; 16384];
    while !stop.load(Ordering::Acquire) {
        let mut p = PollFd { fd, events: 1, revents: 0 };
        // Wake periodically to notice cancellation; netlink wakes us on every change.
        if unsafe { poll(&mut p, 1, 500) } <= 0 {
            continue;
        }
        while unsafe { read(fd, buf.as_mut_ptr().cast(), buf.len()) } > 0 {
            let mut more = PollFd { fd, events: 1, revents: 0 };
            if unsafe { poll(&mut more, 1, 100) } <= 0 {
                break; // a burst of changes is over
            }
        }
        if stop.load(Ordering::Acquire) {
            break;
        }
        evaluate(mon as *mut c_void);
    }
    unsafe { close(fd) };
    darwin_nw_release(mon as *mut c_void);
}

pub extern "C" fn darwin_nw_path_monitor_start(mon: *mut c_void) {
    let Some(m) = as_monitor(mon) else { return };
    {
        let mut st = m.state.lock().unwrap();
        if st.started || st.cancelled {
            return;
        }
        st.started = true;
    }
    evaluate(mon);
    darwin_nw_retain(mon);
    let stop = m.stop.clone();
    let addr = mon as usize;
    if crate::gs_tls::spawn_named("nw-path-monitor", move || watch(addr, stop)).is_err() {
        darwin_nw_release(mon);
    }
}

pub extern "C" fn darwin_nw_path_monitor_cancel(mon: *mut c_void) {
    let Some(m) = as_monitor(mon) else { return };
    {
        let mut st = m.state.lock().unwrap();
        if st.cancelled {
            return;
        }
        st.cancelled = true;
    }
    m.stop.store(true, Ordering::Release);
    darwin_nw_retain(mon);
    crate::sync::dispatch_async_f(queue_of(m), mon, deliver_cancel);
}

// --- path and interface accessors ---

pub extern "C" fn darwin_nw_path_get_status(path: *const c_void) -> c_int {
    as_path(path).map_or(0, |p| p.info.status)
}

pub extern "C" fn darwin_nw_path_uses_interface_type(path: *const c_void, if_type: c_int) -> bool {
    as_path(path).is_some_and(|p| p.info.interfaces.iter().any(|i| i.kind == if_type))
}

pub extern "C" fn darwin_nw_path_is_expensive(path: *const c_void) -> bool {
    as_path(path).is_some_and(|p| p.info.interfaces.first().is_some_and(|i| i.kind == IF_CELLULAR))
}

/// Linux has no Low Data Mode, so no path is constrained.
pub extern "C" fn darwin_nw_path_is_constrained(_path: *const c_void) -> bool {
    false
}

pub extern "C" fn darwin_nw_path_has_ipv4(path: *const c_void) -> bool {
    as_path(path).is_some_and(|p| p.info.has_ipv4)
}

pub extern "C" fn darwin_nw_path_has_ipv6(path: *const c_void) -> bool {
    as_path(path).is_some_and(|p| p.info.has_ipv6)
}

pub extern "C" fn darwin_nw_path_has_dns(path: *const c_void) -> bool {
    as_path(path).is_some_and(|p| p.info.has_dns)
}

pub extern "C" fn darwin_nw_path_is_equal(a: *const c_void, b: *const c_void) -> bool {
    match (as_path(a), as_path(b)) {
        (Some(x), Some(y)) => x.info == y.info,
        _ => false,
    }
}

/// `nw_path_get_unsatisfied_reason`: `nw_path_unsatisfied_reason_not_available` (0); Linux
/// gives no finer reason (no cellular or Wi-Fi denial policies).
pub extern "C" fn darwin_nw_path_get_unsatisfied_reason(_path: *const c_void) -> c_int {
    0
}

/// `nw_path_enumerate_interfaces(path, ^bool(nw_interface_t))`: stops when the block
/// returns false.
pub extern "C" fn darwin_nw_path_enumerate_interfaces(path: *const c_void, block: *mut c_void) {
    let Some(p) = as_path(path) else { return };
    let invoke = block_invoke_fn(block as usize);
    if invoke == 0 {
        return;
    }
    for i in &p.iface_objs {
        if crate::guest_call::call_c(invoke, &[block as u64, *i as u64]) & 0xff == 0 {
            break;
        }
    }
}

pub extern "C" fn darwin_nw_interface_get_type(iface: *const c_void) -> c_int {
    as_iface(iface).map_or(IF_OTHER, |i| i.info.kind)
}

pub extern "C" fn darwin_nw_interface_get_name(iface: *const c_void) -> *const c_char {
    as_iface(iface).map_or(std::ptr::null(), |i| i.name.as_ptr())
}

pub extern "C" fn darwin_nw_interface_get_index(iface: *const c_void) -> u32 {
    as_iface(iface).map_or(0, |i| i.info.index)
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let entries: &[(&'static str, usize)] = &[
        ("_nw_path_monitor_create", darwin_nw_path_monitor_create as *const () as usize),
        ("_nw_path_monitor_create_with_type", darwin_nw_path_monitor_create_with_type as *const () as usize),
        ("_nw_path_monitor_prohibit_interface_type", darwin_nw_path_monitor_prohibit_interface_type as *const () as usize),
        ("_nw_path_monitor_set_queue", darwin_nw_path_monitor_set_queue as *const () as usize),
        ("_nw_path_monitor_set_update_handler", darwin_nw_path_monitor_set_update_handler as *const () as usize),
        ("_nw_path_monitor_set_cancel_handler", darwin_nw_path_monitor_set_cancel_handler as *const () as usize),
        ("_nw_path_monitor_start", darwin_nw_path_monitor_start as *const () as usize),
        ("_nw_path_monitor_cancel", darwin_nw_path_monitor_cancel as *const () as usize),
        ("_nw_path_get_status", darwin_nw_path_get_status as *const () as usize),
        ("_nw_path_uses_interface_type", darwin_nw_path_uses_interface_type as *const () as usize),
        ("_nw_path_is_expensive", darwin_nw_path_is_expensive as *const () as usize),
        ("_nw_path_is_constrained", darwin_nw_path_is_constrained as *const () as usize),
        ("_nw_path_has_ipv4", darwin_nw_path_has_ipv4 as *const () as usize),
        ("_nw_path_has_ipv6", darwin_nw_path_has_ipv6 as *const () as usize),
        ("_nw_path_has_dns", darwin_nw_path_has_dns as *const () as usize),
        ("_nw_path_is_equal", darwin_nw_path_is_equal as *const () as usize),
        ("_nw_path_get_unsatisfied_reason", darwin_nw_path_get_unsatisfied_reason as *const () as usize),
        ("_nw_path_enumerate_interfaces", darwin_nw_path_enumerate_interfaces as *const () as usize),
        ("_nw_interface_get_type", darwin_nw_interface_get_type as *const () as usize),
        ("_nw_interface_get_name", darwin_nw_interface_get_name as *const () as usize),
        ("_nw_interface_get_index", darwin_nw_interface_get_index as *const () as usize),
        ("_nw_retain", darwin_nw_retain as *const () as usize),
        ("_nw_release", darwin_nw_release as *const () as usize),
    ];
    for &(name, addr) in entries {
        syms.insert(name, addr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_path_matches_the_routing_table() {
        let info = current_path(None, &[]);
        let (v4, v6) = default_route_ifaces();
        let up: Vec<&String> = v4.iter().chain(v6.iter()).filter(|n| iface_up(n)).collect();
        assert_eq!(info.status == STATUS_SATISFIED, !up.is_empty());
        for i in &info.interfaces {
            assert!(up.contains(&&i.name), "{} carries a default route", i.name);
            assert!(i.index > 0);
            assert_ne!(i.kind, IF_LOOPBACK);
        }
        // Requiring loopback (never a default route) is unsatisfied.
        assert_eq!(current_path(Some(IF_LOOPBACK), &[]).status, STATUS_UNSATISFIED);
    }

    #[test]
    fn paths_and_interfaces_are_refcounted_objects() {
        let p = new_path(PathInfo {
            status: STATUS_SATISFIED,
            interfaces: vec![IfaceInfo { name: "wlan0".into(), index: 3, kind: IF_WIFI }],
            has_ipv4: true,
            has_ipv6: false,
            has_dns: true,
        }) as *mut c_void;
        assert_eq!(darwin_nw_path_get_status(p), STATUS_SATISFIED);
        assert!(darwin_nw_path_uses_interface_type(p, IF_WIFI));
        assert!(!darwin_nw_path_uses_interface_type(p, IF_WIRED));
        assert!(darwin_nw_path_has_ipv4(p) && !darwin_nw_path_has_ipv6(p) && darwin_nw_path_has_dns(p));
        assert!(darwin_nw_path_is_equal(p, p));
        let iface = unsafe { (&(*(p as *const NwPath)).iface_objs)[0] } as *const c_void;
        assert_eq!(darwin_nw_interface_get_type(iface), IF_WIFI);
        assert_eq!(darwin_nw_interface_get_index(iface), 3);
        assert_eq!(unsafe { std::ffi::CStr::from_ptr(darwin_nw_interface_get_name(iface)) }.to_str().unwrap(), "wlan0");
        darwin_nw_retain(p);
        darwin_nw_release(p);
        assert_eq!(darwin_nw_path_get_status(p), STATUS_SATISFIED);
        darwin_nw_release(p);
    }
}
