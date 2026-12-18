//! Desktop & system C frameworks backed by Linux kernel/freedesktop services:
//! - BZip2 streaming & buffer compression/decompression via `libbz2.so.1.0` (`dlopen`)
//! - DNS resolver (`res_9_*`) over `/etc/resolv.conf` + `libresolv.so.2` (`dlopen`)
//! - SystemConfiguration (`SCError*`, `SCNetworkInterface*`, `SCDynamicStoreKey*`,
//!   `SCDynamicStoreCopyLocalHostName`, `SCDynamicStoreCopyConsoleUser`) over `/sys/class/net`,
//!   `/etc/hostname`, and NSS `getpwuid_r`
//! - DiskArbitration (`DADiskCreateFromVolumePath`, `DADiskCopyWholeDisk`, `DADiskGetBSDName`,
//!   `DADissenter*`, plus real `/proc/mounts` + `/sys/class/block` disk descriptions)
//! - Carbon Pasteboard (`Pasteboard*`) bridged to AppKit `NSPasteboard` (Wayland `wl_data_device`)
//! - Spotlight file metadata (`MDItem*`) over filesystem metadata + Freedesktop xattrs
//!   (`user.xdg.origin.url`, `user.xdg.referrer.url`, `user.obuntu.md.*`)
//! - Launch Services (`LSCopyDefaultRoleHandlerForContentType`, `LSCopyDefaultHandlerForURLScheme`,
//!   `LSRegisterURL`, `LSSharedFileList*`) over `mimeapps.list`/`xdg-mime`, XDG autostart, and
//!   XDG file-manager bookmarks
//! - MediaAccessibility (`MACaptionAppearance*`) over `CFPreferences` (`com.apple.mediaaccessibility`)
//! - Carbon Event Manager (`CreateEvent`, `InstallEventHandler`, `SendEventToEventTarget`,
//!   `ReceiveNextEvent`, `CallNextEventHandler`, `GetEventParameter`, `SetEventParameter`, ...)
//!   and Process Manager (`GetCurrentProcess`, `GetProcessInformation`, `GetProcessPID`,
//!   `SameProcess`, `TransformProcessType`, `SetApplicationIsDaemon`) over `/proc` & `NSApplication`

use super::cfx;
use crate::cg_type_id;
use crate::frameworks::corefoundation::cf::{self, bridge, CFTypeRef};
use crate::frameworks::coregraphics::cg::{color as cgcolor, obj as cgobj};
use crate::frameworks::coretext::ct;
use crate::frameworks::objc;
use crate::frameworks::services::constant_str;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

const SLOT_PASTEBOARD: u16 = 267;
const SLOT_MD_ITEM: u16 = 268;
const SLOT_SHARED_LIST: u16 = 269;
const SLOT_SHARED_ITEM: u16 = 270;
const SLOT_SC_IFACE: u16 = 271;
const SLOT_DA_DISSENTER: u16 = 272;

const OS_NO_ERR: i32 = 0;
const OS_PARAM_ERR: i32 = -50;
const PROC_NOT_FOUND: i32 = -600;
const EVENT_PARAMETER_NOT_FOUND: i32 = -9870;
const EVENT_NOT_HANDLED: i32 = -9874;
const EVENT_LOOP_TIMED_OUT: i32 = -9875;
const BAD_PASTEBOARD_INDEX_ERR: i32 = -25130;
const BAD_PASTEBOARD_ITEM_ERR: i32 = -25131;
const BAD_PASTEBOARD_FLAVOR_ERR: i32 = -25133;
const LS_NOT_AN_APP_ERR: i32 = -10811;

const CF_EPOCH_UNIX_OFFSET: f64 = 978_307_200.0;

fn ptr_eq(a: CFTypeRef, b: CFTypeRef) -> bool {
    a == b
}
fn ptr_hash(p: CFTypeRef) -> u64 {
    p as usize as u64
}

fn cstr_opt(p: *const c_char) -> Option<String> {
    if p.is_null() {
        None
    } else {
        Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
    }
}

fn cf_or_url_path(p: CFTypeRef) -> Option<String> {
    if p.is_null() {
        return None;
    }
    if let Some(s) = cf::string::to_string(p) {
        if let Some(rest) = s.strip_prefix("file://") {
            return Some(percent_decode(rest));
        }
        return Some(s);
    }
    bridge::url_fs_path(p)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((h << 4) | l);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

// ------------------------------------------------------------------ BZip2 (libbz2.so.1.0)

const BZ_PARAM_ERROR: c_int = -2;
const BZ_CONFIG_ERROR: c_int = -9;

dyn_lib!(Bz2Lib, ["libbz2.so.1.0", "libbz2.so.1", "libbz2.so"], {
    fn BZ2_bzDecompressInit(*mut c_void, c_int, c_int) -> c_int;
    fn BZ2_bzDecompress(*mut c_void) -> c_int;
    fn BZ2_bzDecompressEnd(*mut c_void) -> c_int;
    fn BZ2_bzCompressInit(*mut c_void, c_int, c_int, c_int) -> c_int;
    fn BZ2_bzCompress(*mut c_void, c_int) -> c_int;
    fn BZ2_bzCompressEnd(*mut c_void) -> c_int;
    fn BZ2_bzBuffToBuffCompress(*mut u8, *mut c_uint, *mut u8, c_uint, c_int, c_int, c_int) -> c_int;
    fn BZ2_bzBuffToBuffDecompress(*mut u8, *mut c_uint, *mut u8, c_uint, c_int, c_int) -> c_int;
});

unsafe extern "C" fn bz_decompress_init(strm: *mut c_void, verbosity: c_int, small: c_int) -> c_int {
    if strm.is_null() {
        return BZ_PARAM_ERROR;
    }
    match Bz2Lib::get() {
        Some(b) => unsafe { (b.BZ2_bzDecompressInit)(strm, verbosity, small) },
        None => BZ_CONFIG_ERROR,
    }
}
unsafe extern "C" fn bz_decompress(strm: *mut c_void) -> c_int {
    if strm.is_null() {
        return BZ_PARAM_ERROR;
    }
    match Bz2Lib::get() {
        Some(b) => unsafe { (b.BZ2_bzDecompress)(strm) },
        None => BZ_CONFIG_ERROR,
    }
}
unsafe extern "C" fn bz_decompress_end(strm: *mut c_void) -> c_int {
    if strm.is_null() {
        return BZ_PARAM_ERROR;
    }
    match Bz2Lib::get() {
        Some(b) => unsafe { (b.BZ2_bzDecompressEnd)(strm) },
        None => BZ_CONFIG_ERROR,
    }
}
unsafe extern "C" fn bz_compress_init(strm: *mut c_void, bs: c_int, verbosity: c_int, wf: c_int) -> c_int {
    if strm.is_null() {
        return BZ_PARAM_ERROR;
    }
    match Bz2Lib::get() {
        Some(b) => unsafe { (b.BZ2_bzCompressInit)(strm, bs, verbosity, wf) },
        None => BZ_CONFIG_ERROR,
    }
}
unsafe extern "C" fn bz_compress(strm: *mut c_void, action: c_int) -> c_int {
    if strm.is_null() {
        return BZ_PARAM_ERROR;
    }
    match Bz2Lib::get() {
        Some(b) => unsafe { (b.BZ2_bzCompress)(strm, action) },
        None => BZ_CONFIG_ERROR,
    }
}
unsafe extern "C" fn bz_compress_end(strm: *mut c_void) -> c_int {
    if strm.is_null() {
        return BZ_PARAM_ERROR;
    }
    match Bz2Lib::get() {
        Some(b) => unsafe { (b.BZ2_bzCompressEnd)(strm) },
        None => BZ_CONFIG_ERROR,
    }
}
unsafe extern "C" fn bz_buff_compress(
    dest: *mut u8,
    dest_len: *mut c_uint,
    source: *mut u8,
    source_len: c_uint,
    bs: c_int,
    verbosity: c_int,
    wf: c_int,
) -> c_int {
    if dest.is_null() || dest_len.is_null() || (source.is_null() && source_len > 0) {
        return BZ_PARAM_ERROR;
    }
    match Bz2Lib::get() {
        Some(b) => unsafe { (b.BZ2_bzBuffToBuffCompress)(dest, dest_len, source, source_len, bs, verbosity, wf) },
        None => BZ_CONFIG_ERROR,
    }
}
unsafe extern "C" fn bz_buff_decompress(
    dest: *mut u8,
    dest_len: *mut c_uint,
    source: *mut u8,
    source_len: c_uint,
    small: c_int,
    verbosity: c_int,
) -> c_int {
    if dest.is_null() || dest_len.is_null() || (source.is_null() && source_len > 0) {
        return BZ_PARAM_ERROR;
    }
    match Bz2Lib::get() {
        Some(b) => unsafe { (b.BZ2_bzBuffToBuffDecompress)(dest, dest_len, source, source_len, small, verbosity) },
        None => BZ_CONFIG_ERROR,
    }
}

// ------------------------------------------------------------------ DNS Resolver (res_9_*)

const MAC_AF_INET: u8 = 2;
const MAC_AF_INET6: u8 = 30;
const RES_UNION_SIZE: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DnsServer {
    V4(Ipv4Addr, u16),
    V6(Ipv6Addr, u32, u16),
}

impl DnsServer {
    fn write_bsd_union(&self, out: &mut [u8; RES_UNION_SIZE]) {
        out.fill(0);
        match *self {
            DnsServer::V4(ip, port) => {
                out[0] = 16; // sin_len
                out[1] = MAC_AF_INET;
                out[2..4].copy_from_slice(&port.to_be_bytes());
                out[4..8].copy_from_slice(&ip.octets());
            }
            DnsServer::V6(ip, scope, port) => {
                out[0] = 28; // sin6_len
                out[1] = MAC_AF_INET6;
                out[2..4].copy_from_slice(&port.to_be_bytes());
                // flowinfo = 0 at 4..8
                out[8..24].copy_from_slice(&ip.octets());
                out[24..28].copy_from_slice(&scope.to_ne_bytes());
            }
        }
    }
}

fn iface_index(name: &str) -> u32 {
    extern "C" {
        fn if_nametoindex(ifname: *const c_char) -> c_uint;
    }
    if let Ok(n) = name.parse::<u32>() {
        return n;
    }
    CString::new(name)
        .ok()
        .map(|c| unsafe { if_nametoindex(c.as_ptr()) })
        .unwrap_or(0)
}

pub fn parse_resolv_conf(text: &str) -> Vec<DnsServer> {
    let mut out = Vec::new();
    for raw in text.lines() {
        let line = raw.split(['#', ';']).next().unwrap_or("").trim();
        let mut parts = line.split_whitespace();
        if parts.next() != Some("nameserver") {
            continue;
        }
        let Some(tok) = parts.next() else { continue };
        if let Ok(ip4) = tok.parse::<Ipv4Addr>() {
            out.push(DnsServer::V4(ip4, 53));
            continue;
        }
        let (addr_s, scope) = match tok.split_once('%') {
            Some((a, sc)) => (a, iface_index(sc)),
            None => (tok, 0),
        };
        if let Ok(ip6) = addr_s.parse::<Ipv6Addr>() {
            out.push(DnsServer::V6(ip6, scope, 53));
        }
    }
    out
}

fn read_system_dns() -> Vec<DnsServer> {
    let text = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
    let mut list = parse_resolv_conf(&text);
    if list.is_empty() && Path::new("/etc/resolv.conf").exists() {
        list.push(DnsServer::V4(Ipv4Addr::new(127, 0, 0, 53), 53));
    }
    list
}

fn res_states() -> &'static Mutex<HashMap<usize, Vec<DnsServer>>> {
    static S: OnceLock<Mutex<HashMap<usize, Vec<DnsServer>>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

unsafe fn populate_res_state_header(statp: *mut u8, servers: &[DnsServer]) {
    if statp.is_null() {
        return;
    }
    // macOS `struct __res_9_state` layout (x86_64, 552 bytes):
    // 0: int retrans (4), 4: int retry (4), 8: u_long options (8), 16: int nscount (4),
    // 20: struct sockaddr_in nsaddr_list[3] (48 bytes -> ends at 68),
    // 68: u_short id (2), 72: char *dnsrch[7] (56), 128: char defdname[256],
    // 384: u_long pfcode (8), 392: ndots:4 | nsort:4.
    unsafe {
        std::ptr::write_bytes(statp, 0, 552);
        (statp as *mut i32).write_unaligned(5);
        (statp.add(4) as *mut i32).write_unaligned(2);
        // RES_INIT (0x1) | RES_RECURSE (0x40) | RES_DEFNAMES (0x80) | RES_DNSRCH (0x200)
        (statp.add(8) as *mut u64).write_unaligned(0x02c1);
        let mut n4 = 0usize;
        for s in servers {
            if let DnsServer::V4(ip, port) = *s {
                if n4 < 3 {
                    let slot = statp.add(20 + n4 * 16);
                    std::ptr::write_bytes(slot, 0, 16);
                    *slot = 16;
                    *slot.add(1) = MAC_AF_INET;
                    std::ptr::copy_nonoverlapping(port.to_be_bytes().as_ptr(), slot.add(2), 2);
                    std::ptr::copy_nonoverlapping(ip.octets().as_ptr(), slot.add(4), 4);
                    n4 += 1;
                }
            }
        }
        (statp.add(16) as *mut i32).write_unaligned(n4 as i32);
        *statp.add(392) = 1; // ndots = 1, nsort = 0
    }
}

unsafe extern "C" fn res_9_init() -> c_int {
    let servers = read_system_dns();
    if servers.is_empty() {
        return -1;
    }
    res_states().lock().unwrap_or_else(|e| e.into_inner()).insert(0, servers);
    0
}

unsafe extern "C" fn res_9_ninit(statp: *mut u8) -> c_int {
    if statp.is_null() {
        return -1;
    }
    let servers = read_system_dns();
    if servers.is_empty() {
        return -1;
    }
    unsafe { populate_res_state_header(statp, &servers) };
    res_states().lock().unwrap_or_else(|e| e.into_inner()).insert(statp as usize, servers);
    0
}

unsafe extern "C" fn res_9_ndestroy(statp: *mut u8) {
    if !statp.is_null() {
        res_states().lock().unwrap_or_else(|e| e.into_inner()).remove(&(statp as usize));
    }
}

unsafe extern "C" fn res_9_getservers(statp: *const u8, addresses: *mut [u8; RES_UNION_SIZE], maxaddrs: c_int) -> c_int {
    let key = statp as usize;
    let servers = {
        let g = res_states().lock().unwrap_or_else(|e| e.into_inner());
        g.get(&key).cloned().unwrap_or_else(read_system_dns)
    };
    if !addresses.is_null() && maxaddrs > 0 {
        let cap = (maxaddrs as usize).min(servers.len());
        for (i, srv) in servers.iter().take(cap).enumerate() {
            srv.write_bsd_union(unsafe { &mut *addresses.add(i) });
        }
    }
    servers.len() as c_int
}

dyn_lib!(ResolvLib, ["libc.so.6", "libresolv.so.2"], {
    fn res_query(*const c_char, c_int, c_int, *mut u8, c_int) -> c_int;
    fn res_search(*const c_char, c_int, c_int, *mut u8, c_int) -> c_int;
    fn dn_expand(*const u8, *const u8, *const u8, *mut c_char, c_int) -> c_int;
});

unsafe extern "C" fn res_9_query(dname: *const c_char, class: c_int, ty: c_int, answer: *mut u8, anslen: c_int) -> c_int {
    match ResolvLib::get() {
        Some(r) => unsafe { (r.res_query)(dname, class, ty, answer, anslen) },
        None => -1,
    }
}
unsafe extern "C" fn res_9_nquery(_statp: *mut u8, dname: *const c_char, class: c_int, ty: c_int, answer: *mut u8, anslen: c_int) -> c_int {
    unsafe { res_9_query(dname, class, ty, answer, anslen) }
}
unsafe extern "C" fn res_9_search(dname: *const c_char, class: c_int, ty: c_int, answer: *mut u8, anslen: c_int) -> c_int {
    match ResolvLib::get() {
        Some(r) => unsafe { (r.res_search)(dname, class, ty, answer, anslen) },
        None => -1,
    }
}
unsafe extern "C" fn res_9_nsearch(_statp: *mut u8, dname: *const c_char, class: c_int, ty: c_int, answer: *mut u8, anslen: c_int) -> c_int {
    unsafe { res_9_search(dname, class, ty, answer, anslen) }
}
unsafe extern "C" fn res_9_dn_expand(msg: *const u8, eom: *const u8, comp: *const u8, exp: *mut c_char, len: c_int) -> c_int {
    match ResolvLib::get() {
        Some(r) => unsafe { (r.dn_expand)(msg, eom, comp, exp, len) },
        None => -1,
    }
}

// ------------------------------------------------------------------ SystemConfiguration extras

thread_local! {
    static SC_ERR: Cell<i32> = const { Cell::new(0) };
}

struct ScIface {
    bsd: CFTypeRef,
    mac: CFTypeRef,
    kind: CFTypeRef,
    display: CFTypeRef,
}
unsafe impl Send for ScIface {}
unsafe impl Sync for ScIface {}

fn sc_iface_tid() -> u16 {
    cg_type_id!(SLOT_SC_IFACE, sc_iface_destroy, sc_iface_eq, ptr_hash, sc_iface_desc)
}
fn sc_iface_destroy(p: CFTypeRef) {
    if let Some(i) = cgobj::body::<ScIface>(p, sc_iface_tid()) {
        cf::release(i.bsd);
        if !i.mac.is_null() {
            cf::release(i.mac);
        }
        cf::release(i.kind);
        cf::release(i.display);
    }
    cgobj::free::<ScIface>(p);
}
fn sc_iface_eq(a: CFTypeRef, b: CFTypeRef) -> bool {
    match (cgobj::body::<ScIface>(a, sc_iface_tid()), cgobj::body::<ScIface>(b, sc_iface_tid())) {
        (Some(x), Some(y)) => cf::equal(x.bsd, y.bsd),
        _ => false,
    }
}
fn sc_iface_desc(p: CFTypeRef) -> String {
    cgobj::body::<ScIface>(p, sc_iface_tid())
        .and_then(|i| cf::string::to_string(i.bsd))
        .map(|n| format!("<SCNetworkInterface {n}>"))
        .unwrap_or_else(|| "<SCNetworkInterface>".into())
}

unsafe extern "C" fn sc_iface_get_type_id() -> usize {
    sc_iface_tid() as usize
}

unsafe extern "C" fn sc_error() -> i32 {
    SC_ERR.with(|c| c.get())
}

unsafe extern "C" fn sc_error_string(status: i32) -> *const c_char {
    let s: &'static CStr = match status {
        0 => c"Success!",
        1001 => c"Failed!",
        1002 => c"Invalid argument",
        1003 => c"Permission denied",
        1004 => c"No such key",
        1005 => c"Key exists",
        1006 => c"Locked",
        1007 => c"Need lock",
        2001 => c"No daemon session",
        3001 => c"No preferences session",
        4001 => c"Reachability unknown",
        _ => c"SystemConfiguration error",
    };
    s.as_ptr()
}

unsafe extern "C" fn sc_preferences_create(_alloc: CFTypeRef, name: CFTypeRef, _prefs_id: CFTypeRef) -> CFTypeRef {
    SC_ERR.with(|c| c.set(0));
    let label = cf::string::to_string(name).unwrap_or_else(|| "SystemConfiguration".into());
    cfx::s(&label)
}

unsafe extern "C" fn sc_network_service_copy_all(_prefs: CFTypeRef) -> CFTypeRef {
    sc_network_interface_copy_all()
}

unsafe extern "C" fn sc_network_service_get_interface(svc: CFTypeRef) -> CFTypeRef {
    svc
}

unsafe extern "C" fn sc_network_service_get_service_id(svc: CFTypeRef) -> CFTypeRef {
    sc_network_interface_get_bsd_name(svc)
}

unsafe extern "C" fn sc_network_connection_create_with_service_id(
    _alloc: CFTypeRef,
    service_id: CFTypeRef,
    _callout: usize,
    _ctx: *const c_void,
) -> CFTypeRef {
    SC_ERR.with(|c| c.set(0));
    let name = cf::string::to_string(service_id).unwrap_or_default();
    cfx::s(&name)
}

unsafe extern "C" fn sc_network_connection_get_status(conn: CFTypeRef) -> i32 {
    let name = cf::string::to_string(conn).unwrap_or_default();
    if name.is_empty() {
        return 0; // kSCNetworkConnectionDisconnected
    }
    let dir = Path::new("/sys/class/net").join(&name);
    let up = std::fs::read_to_string(dir.join("operstate"))
        .map(|s| s.trim() == "up")
        .unwrap_or(false)
        || std::fs::read_to_string(dir.join("carrier"))
            .map(|s| s.trim() == "1")
            .unwrap_or(false);
    if up { 2 } else { 0 } // kSCNetworkConnectionConnected = 2
}

unsafe extern "C" fn sc_network_interface_copy_all() -> CFTypeRef {
    SC_ERR.with(|c| c.set(0));
    let mut items = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/sys/class/net") {
        let mut names: Vec<String> = rd
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n != "lo")
            .collect();
        names.sort();
        for name in names {
            let dir = Path::new("/sys/class/net").join(&name);
            let arphrd = std::fs::read_to_string(dir.join("type"))
                .ok()
                .and_then(|s| s.trim().parse::<u32>().ok())
                .unwrap_or(1);
            let is_wifi = dir.join("wireless").exists()
                || dir.join("phy80211").exists()
                || name.starts_with("wl");
            let (kind, disp) = if is_wifi {
                ("IEEE80211", format!("Wi-Fi ({name})"))
            } else if arphrd == 512 {
                ("PPP", format!("PPP ({name})"))
            } else if arphrd == 1 {
                ("Ethernet", format!("Ethernet ({name})"))
            } else {
                ("IPv4", name.clone())
            };
            let mac_raw = std::fs::read_to_string(dir.join("address"))
                .unwrap_or_default()
                .trim()
                .to_string();
            let mac = if !mac_raw.is_empty() && mac_raw != "00:00:00:00:00:00" {
                cfx::s(&mac_raw)
            } else {
                std::ptr::null()
            };
            items.push(cgobj::adopt(
                sc_iface_tid(),
                ScIface {
                    bsd: cfx::s(&name),
                    mac,
                    kind: cfx::s(kind),
                    display: cfx::s(&disp),
                },
            ));
        }
    }
    cfx::arr(items)
}

unsafe extern "C" fn sc_network_interface_get_bsd_name(iface: CFTypeRef) -> CFTypeRef {
    cgobj::body::<ScIface>(iface, sc_iface_tid()).map(|i| i.bsd).unwrap_or(std::ptr::null())
}
unsafe extern "C" fn sc_network_interface_get_hw_addr(iface: CFTypeRef) -> CFTypeRef {
    cgobj::body::<ScIface>(iface, sc_iface_tid()).map(|i| i.mac).unwrap_or(std::ptr::null())
}
unsafe extern "C" fn sc_network_interface_get_type(iface: CFTypeRef) -> CFTypeRef {
    cgobj::body::<ScIface>(iface, sc_iface_tid()).map(|i| i.kind).unwrap_or(std::ptr::null())
}
unsafe extern "C" fn sc_network_interface_get_display_name(iface: CFTypeRef) -> CFTypeRef {
    cgobj::body::<ScIface>(iface, sc_iface_tid()).map(|i| i.display).unwrap_or(std::ptr::null())
}

unsafe extern "C" fn sc_key_create_proxies(_alloc: CFTypeRef) -> CFTypeRef {
    cfx::s("State:/Network/Global/Proxies")
}
unsafe extern "C" fn sc_key_create_net_global(_alloc: CFTypeRef, domain: CFTypeRef, entity: CFTypeRef) -> CFTypeRef {
    let dom = cfx::text(domain).unwrap_or_else(|| "State".into());
    let ent = cfx::text(entity).unwrap_or_else(|| "IPv4".into());
    cfx::s(&format!("{dom}:/Network/Global/{ent}"))
}
unsafe extern "C" fn sc_key_create_net_iface(_alloc: CFTypeRef, domain: CFTypeRef, ifname: CFTypeRef, entity: CFTypeRef) -> CFTypeRef {
    let dom = cfx::text(domain).unwrap_or_else(|| "State".into());
    let ifn = cfx::text(ifname).unwrap_or_else(|| "*".into());
    let ent = cfx::text(entity).unwrap_or_else(|| "IPv4".into());
    cfx::s(&format!("{dom}:/Network/Interface/{ifn}/{ent}"))
}
unsafe extern "C" fn sc_copy_local_host_name(_store: CFTypeRef) -> CFTypeRef {
    let raw = std::fs::read_to_string("/etc/hostname").unwrap_or_else(|_| "obuntu".into());
    let short = raw.trim().split('.').next().unwrap_or("obuntu");
    cfx::s(if short.is_empty() { "obuntu" } else { short })
}

#[repr(C)]
struct Passwd {
    pw_name: *mut c_char,
    pw_passwd: *mut c_char,
    pw_uid: u32,
    pw_gid: u32,
    pw_gecos: *mut c_char,
    pw_dir: *mut c_char,
    pw_shell: *mut c_char,
}

unsafe extern "C" fn sc_copy_console_user(_store: CFTypeRef, uid_out: *mut u32, gid_out: *mut u32) -> CFTypeRef {
    extern "C" {
        fn geteuid() -> u32;
        fn getegid() -> u32;
        fn getpwuid_r(uid: u32, pwd: *mut Passwd, buf: *mut c_char, buflen: usize, result: *mut *mut Passwd) -> c_int;
    }
    let uid = unsafe { geteuid() };
    let gid = unsafe { getegid() };
    if !uid_out.is_null() {
        unsafe { *uid_out = uid };
    }
    if !gid_out.is_null() {
        unsafe { *gid_out = gid };
    }
    let mut pwd = std::mem::MaybeUninit::<Passwd>::zeroed();
    let mut buf = [0i8; 2048];
    let mut res: *mut Passwd = std::ptr::null_mut();
    let name = if unsafe { getpwuid_r(uid, pwd.as_mut_ptr(), buf.as_mut_ptr(), buf.len(), &mut res) } == 0 && !res.is_null() {
        let p = unsafe { pwd.assume_init() };
        cstr_opt(p.pw_name).unwrap_or_default()
    } else {
        std::env::var("USER").unwrap_or_else(|_| "user".into())
    };
    cfx::s(if name.is_empty() { "user" } else { &name })
}

// ------------------------------------------------------------------ DiskArbitration (Linux /proc/mounts + /sys/class/block)

#[derive(Clone, Debug, Default)]
pub(crate) struct LinuxDiskInfo {
    pub bsd: String,
    pub whole_bsd: String,
    pub mount_path: Option<String>,
    pub fs_kind: Option<String>,
    pub volume_name: String,
    pub volume_uuid: Option<String>,
    pub size_bytes: u64,
    pub removable: bool,
    pub writable: bool,
    pub whole_media: bool,
    pub vendor: Option<String>,
    pub model: Option<String>,
    pub revision: Option<String>,
}

fn unescape_octal_mount(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && (b'0'..=b'7').contains(&b[i + 1]) && (b'0'..=b'7').contains(&b[i + 2]) && (b'0'..=b'7').contains(&b[i + 3]) {
            let v = ((b[i + 1] - b'0') << 6) | ((b[i + 2] - b'0') << 3) | (b[i + 3] - b'0');
            out.push(v as char);
            i += 4;
        } else {
            out.push(b[i] as char);
            i += 1;
        }
    }
    out
}

pub(crate) fn bsd_for_volume_path(vol_path: &str) -> Option<String> {
    let target = std::fs::canonicalize(vol_path).unwrap_or_else(|_| PathBuf::from(vol_path));
    let target_s = target.to_string_lossy();
    let mounts = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
    let mut best: Option<(usize, String)> = None;
    for line in mounts.lines() {
        let mut cols = line.split_whitespace();
        let dev = cols.next().unwrap_or("");
        let mp = unescape_octal_mount(cols.next().unwrap_or(""));
        if !dev.starts_with("/dev/") {
            continue;
        }
        if target_s == mp || (mp == "/" && target_s.starts_with('/')) || target_s.starts_with(&format!("{mp}/")) {
            let score = mp.len();
            if best.as_ref().map(|(b, _)| score >= *b).unwrap_or(true) {
                let real_dev = std::fs::canonicalize(dev).unwrap_or_else(|_| PathBuf::from(dev));
                if let Some(name) = real_dev.file_name().and_then(|s| s.to_str()) {
                    best = Some((score, name.to_string()));
                }
            }
        }
    }
    best.map(|(_, b)| b)
}

fn symlink_match_in_dir(dir: &str, bsd: &str) -> Option<String> {
    let rd = std::fs::read_dir(dir).ok()?;
    for entry in rd.flatten() {
        if let Ok(target) = std::fs::read_link(entry.path()) {
            if target.file_name().and_then(|s| s.to_str()) == Some(bsd) {
                return entry.file_name().into_string().ok().map(|s| unescape_octal_mount(&s));
            }
        }
    }
    None
}

pub(crate) fn inspect_linux_disk(raw_name: &str) -> Option<LinuxDiskInfo> {
    let bsd = raw_name.trim().trim_start_matches("/dev/").to_string();
    if bsd.is_empty() || bsd.contains('/') {
        return None;
    }
    let sys = Path::new("/sys/class/block").join(&bsd);
    if !sys.exists() {
        return None;
    }
    let canonical = std::fs::canonicalize(&sys).ok()?;
    let is_partition = sys.join("partition").exists();
    let whole_dir = if is_partition {
        canonical.parent().map(Path::to_path_buf).unwrap_or_else(|| canonical.clone())
    } else {
        canonical.clone()
    };
    let whole_bsd = whole_dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&bsd)
        .to_string();

    let read_trim = |p: PathBuf| std::fs::read_to_string(p).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let sectors = read_trim(sys.join("size")).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let removable = read_trim(whole_dir.join("removable")).as_deref() == Some("1");
    let ro = read_trim(sys.join("ro")).as_deref() == Some("1");

    let dev_dir = if sys.join("device").exists() { sys.join("device") } else { whole_dir.join("device") };
    let vendor = read_trim(dev_dir.join("vendor"));
    let model = read_trim(dev_dir.join("model"));
    let revision = read_trim(dev_dir.join("rev")).or_else(|| read_trim(dev_dir.join("firmware_rev")));

    let dev_path = format!("/dev/{bsd}");
    let mut mount_path = None;
    let mut fs_kind = None;
    let mut mount_ro = false;
    if let Ok(mounts) = std::fs::read_to_string("/proc/mounts") {
        for line in mounts.lines() {
            let mut cols = line.split_whitespace();
            let d = cols.next().unwrap_or("");
            let mp = unescape_octal_mount(cols.next().unwrap_or(""));
            let fstype = cols.next().unwrap_or("");
            let opts = cols.next().unwrap_or("");
            let matches_dev = d == dev_path
                || (d.starts_with("/dev/")
                    && std::fs::canonicalize(d)
                        .ok()
                        .and_then(|p| p.file_name().map(|n| n == bsd.as_str()))
                        .unwrap_or(false));
            if matches_dev {
                mount_path = Some(mp);
                fs_kind = Some(fstype.to_string());
                mount_ro = opts.split(',').any(|o| o == "ro");
                break;
            }
        }
    }

    let volume_uuid = symlink_match_in_dir("/dev/disk/by-uuid", &bsd);
    let label = symlink_match_in_dir("/dev/disk/by-label", &bsd);
    let volume_name = label.unwrap_or_else(|| match mount_path.as_deref() {
        Some("/") => "Obuntu".into(),
        Some(mp) => Path::new(mp).file_name().and_then(|s| s.to_str()).unwrap_or(&bsd).to_string(),
        None => bsd.clone(),
    });

    Some(LinuxDiskInfo {
        bsd,
        whole_bsd,
        mount_path,
        fs_kind,
        volume_name,
        volume_uuid,
        size_bytes: sectors.saturating_mul(512),
        removable,
        writable: !ro && !mount_ro,
        whole_media: !is_partition,
        vendor,
        model,
        revision,
    })
}

pub(crate) fn disk_description_cf(info: &LinuxDiskInfo) -> CFTypeRef {
    let mut pairs = vec![
        (cfx::s("DAMediaBSDName"), cfx::s(&info.bsd)),
        (cfx::s("DAVolumeName"), cfx::s(&info.volume_name)),
        (cfx::s("DAMediaSize"), cfx::int(info.size_bytes as i64)),
        (cfx::s("DAMediaRemovable"), cfx::boolean(info.removable)),
        (cfx::s("DAMediaWritable"), cfx::boolean(info.writable)),
        (cfx::s("DAMediaWhole"), cfx::boolean(info.whole_media)),
        (cfx::s("DAVolumeMountable"), cfx::boolean(info.fs_kind.is_some() || !info.whole_media)),
    ];
    if let Some(mp) = &info.mount_path {
        let s = cfx::s(mp);
        let u = bridge::url_from_path(s, true);
        cf::release(s);
        if !u.is_null() {
            pairs.push((cfx::s("DAVolumePath"), u));
        }
    }
    if let Some(fs) = &info.fs_kind {
        pairs.push((cfx::s("DAVolumeKind"), cfx::s(fs)));
    }
    if let Some(uuid) = &info.volume_uuid {
        pairs.push((cfx::s("DAVolumeUUID"), cfx::s(uuid)));
    }
    if let Some(v) = &info.vendor {
        pairs.push((cfx::s("DADeviceVendor"), cfx::s(v)));
    }
    if let Some(m) = &info.model {
        pairs.push((cfx::s("DADeviceModel"), cfx::s(m)));
    }
    if let Some(r) = &info.revision {
        pairs.push((cfx::s("DADeviceRevision"), cfx::s(r)));
    }
    cfx::dict(pairs)
}

struct Dissenter {
    status: i32,
    text: CFTypeRef,
}
unsafe impl Send for Dissenter {}
unsafe impl Sync for Dissenter {}

fn dissenter_tid() -> u16 {
    cg_type_id!(SLOT_DA_DISSENTER, dissenter_destroy, ptr_eq, ptr_hash, dissenter_desc)
}
fn dissenter_destroy(p: CFTypeRef) {
    if let Some(d) = cgobj::body::<Dissenter>(p, dissenter_tid()) {
        if !d.text.is_null() {
            cf::release(d.text);
        }
    }
    cgobj::free::<Dissenter>(p);
}
fn dissenter_desc(p: CFTypeRef) -> String {
    cgobj::body::<Dissenter>(p, dissenter_tid())
        .map(|d| format!("<DADissenter status={:#x}>", d.status))
        .unwrap_or_else(|| "<DADissenter>".into())
}

unsafe extern "C" fn da_dissenter_create(_alloc: CFTypeRef, status: i32, string: CFTypeRef) -> CFTypeRef {
    let text = if string.is_null() { std::ptr::null() } else { cf::retain(string) };
    cgobj::adopt(dissenter_tid(), Dissenter { status, text })
}
unsafe extern "C" fn da_dissenter_get_status(d: CFTypeRef) -> i32 {
    cgobj::body::<Dissenter>(d, dissenter_tid()).map(|x| x.status).unwrap_or(0)
}
unsafe extern "C" fn da_dissenter_get_status_string(d: CFTypeRef) -> CFTypeRef {
    cgobj::body::<Dissenter>(d, dissenter_tid()).map(|x| x.text).unwrap_or(std::ptr::null())
}

unsafe extern "C" fn da_disk_create_from_volume_path(_alloc: CFTypeRef, session: CFTypeRef, path_url: CFTypeRef) -> CFTypeRef {
    let Some(path) = cf_or_url_path(path_url) else { return std::ptr::null() };
    let Some(bsd) = bsd_for_volume_path(&path) else { return std::ptr::null() };
    crate::frameworks::services::da_disk_from_bsd(session, &bsd)
}
unsafe extern "C" fn da_disk_get_bsd_name(disk: CFTypeRef) -> *const c_char {
    crate::frameworks::services::da_disk_bsd_cstr(disk)
}
unsafe extern "C" fn da_disk_copy_whole_disk(disk: CFTypeRef) -> CFTypeRef {
    let Some(bsd) = crate::frameworks::services::da_disk_bsd(disk) else { return std::ptr::null() };
    let whole = inspect_linux_disk(&bsd).map(|i| i.whole_bsd).unwrap_or(bsd);
    crate::frameworks::services::da_disk_from_bsd(std::ptr::null(), &whole)
}
unsafe extern "C" fn da_disk_copy_io_media(_disk: CFTypeRef) -> u32 {
    0 // MACH_PORT_NULL: no raw IOKit IOMedia port on Linux
}
unsafe extern "C" fn da_disk_claim(
    disk: CFTypeRef,
    _opts: u32,
    _release_cb: u64,
    _release_ctx: u64,
    cb: u64,
    ctx: u64,
) {
    if cb != 0 {
        let cb = crate::rosetta::bridge::ensure_host_callable(cb);
        let f: extern "C" fn(CFTypeRef, CFTypeRef, u64) = unsafe { std::mem::transmute(cb) };
        f(disk, std::ptr::null(), ctx);
    }
}
unsafe extern "C" fn da_disk_unclaim(_disk: CFTypeRef) {}
unsafe extern "C" fn da_disk_unmount_or_eject(disk: CFTypeRef, _opts: u32, cb: u64, ctx: u64) {
    if cb != 0 {
        let dissenter = da_dissenter_create(std::ptr::null(), -119930868 /* kDAReturnUnsupported */, std::ptr::null());
        let cb = crate::rosetta::bridge::ensure_host_callable(cb);
        let f: extern "C" fn(CFTypeRef, CFTypeRef, u64) = unsafe { std::mem::transmute(cb) };
        f(disk, dissenter, ctx);
        cf::release(dissenter);
    }
}
unsafe extern "C" fn da_register_cb_5(_sess: CFTypeRef, _match_dict: CFTypeRef, _watch: CFTypeRef, _cb: u64, _ctx: u64) {}
unsafe extern "C" fn da_register_cb_4(_sess: CFTypeRef, _match_dict: CFTypeRef, _cb: u64, _ctx: u64) {}
unsafe extern "C" fn da_unregister_cb(_sess: CFTypeRef, _cb: u64, _ctx: u64) {}
unsafe extern "C" fn sm_job_bless(_domain: CFTypeRef, _label: CFTypeRef, _auth: CFTypeRef, err_out: *mut CFTypeRef) -> u8 {
    if !err_out.is_null() {
        let dom = bridge::str_new("CFErrorDomainPOSIX", false);
        let err = bridge::err_new(dom, 78 /* ENOSYS */, std::ptr::null());
        cf::release(dom);
        unsafe { *err_out = err };
    }
    0
}

// ------------------------------------------------------------------ Carbon Pasteboard -> AppKit NSPasteboard

struct CarbonPasteboard {
    nspb: u64,
    last_change: Mutex<i64>,
}
unsafe impl Send for CarbonPasteboard {}
unsafe impl Sync for CarbonPasteboard {}

fn pb_tid() -> u16 {
    cg_type_id!(SLOT_PASTEBOARD, pb_destroy, ptr_eq, ptr_hash, pb_desc)
}
fn pb_destroy(p: CFTypeRef) {
    if let Some(pb) = cgobj::body::<CarbonPasteboard>(p, pb_tid()) {
        if pb.nspb != 0 {
            objc::root_release(pb.nspb);
        }
    }
    cgobj::free::<CarbonPasteboard>(p);
}
fn pb_desc(_p: CFTypeRef) -> String {
    "<Pasteboard>".into()
}

unsafe extern "C" fn pb_get_type_id() -> usize {
    pb_tid() as usize
}

unsafe extern "C" fn pasteboard_create(name: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return OS_PARAM_ERR;
    }
    crate::frameworks::appkit::ensure();
    let cls = objc::class_by_name("NSPasteboard");
    if cls == 0 {
        unsafe { *out = std::ptr::null() };
        return OS_PARAM_ERR;
    }
    let requested = cfx::text(name).unwrap_or_default();
    let nspb = if requested.is_empty() || requested == "com.apple.pasteboard.clipboard" || requested == "Apple CFPasteboard general" {
        unsafe { objc::msg_send(cls, "generalPasteboard", &[]) }
    } else if requested == "com.apple.pasteboard.find" {
        let s = cfx::s("Apple CFPasteboard find");
        let b = unsafe { objc::msg_send(cls, "pasteboardWithName:", &[s as u64]) };
        cf::release(s);
        b
    } else {
        let s = cfx::s(&requested);
        let b = unsafe { objc::msg_send(cls, "pasteboardWithName:", &[s as u64]) };
        cf::release(s);
        b
    };
    if nspb == 0 {
        unsafe { *out = std::ptr::null() };
        return OS_PARAM_ERR;
    }
    objc::root_retain(nspb);
    let change = unsafe { objc::msg_send(nspb, "changeCount", &[]) as i64 };
    unsafe {
        *out = cgobj::adopt(pb_tid(), CarbonPasteboard { nspb, last_change: Mutex::new(change) });
    }
    OS_NO_ERR
}

unsafe extern "C" fn pasteboard_synchronize(pb: CFTypeRef) -> u32 {
    let Some(b) = cgobj::body::<CarbonPasteboard>(pb, pb_tid()) else { return 0 };
    let now = unsafe { objc::msg_send(b.nspb, "changeCount", &[]) as i64 };
    let mut last = b.last_change.lock().unwrap_or_else(|e| e.into_inner());
    if now != *last {
        *last = now;
        1 // kPasteboardModified
    } else {
        0
    }
}

unsafe extern "C" fn pasteboard_clear(pb: CFTypeRef) -> i32 {
    let Some(b) = cgobj::body::<CarbonPasteboard>(pb, pb_tid()) else { return OS_PARAM_ERR };
    let now = unsafe { objc::msg_send(b.nspb, "clearContents", &[]) as i64 };
    *b.last_change.lock().unwrap_or_else(|e| e.into_inner()) = now;
    OS_NO_ERR
}

unsafe extern "C" fn pasteboard_get_item_count(pb: CFTypeRef, out_count: *mut usize) -> i32 {
    if out_count.is_null() {
        return OS_PARAM_ERR;
    }
    let Some(b) = cgobj::body::<CarbonPasteboard>(pb, pb_tid()) else { return OS_PARAM_ERR };
    let items = unsafe { objc::msg_send(b.nspb, "pasteboardItems", &[]) };
    let count = if items == 0 { 0 } else { unsafe { objc::msg_send(items, "count", &[]) as usize } };
    unsafe { *out_count = count };
    OS_NO_ERR
}

unsafe extern "C" fn pasteboard_get_item_identifier(pb: CFTypeRef, index: usize, out_id: *mut usize) -> i32 {
    if out_id.is_null() {
        return OS_PARAM_ERR;
    }
    let mut count = 0usize;
    let rc = unsafe { pasteboard_get_item_count(pb, &mut count) };
    if rc != OS_NO_ERR {
        return rc;
    }
    if index == 0 || index > count {
        return BAD_PASTEBOARD_INDEX_ERR;
    }
    unsafe { *out_id = index };
    OS_NO_ERR
}

fn pb_item_at(b: &CarbonPasteboard, item_id: usize) -> Option<u64> {
    if item_id == 0 {
        return None;
    }
    let items = unsafe { objc::msg_send(b.nspb, "pasteboardItems", &[]) };
    if items == 0 {
        return None;
    }
    let count = unsafe { objc::msg_send(items, "count", &[]) as usize };
    if item_id > count {
        return None;
    }
    let it = unsafe { objc::msg_send(items, "objectAtIndex:", &[(item_id - 1) as u64]) };
    (it != 0).then_some(it)
}

unsafe extern "C" fn pasteboard_copy_item_flavors(pb: CFTypeRef, item_id: usize, out_types: *mut CFTypeRef) -> i32 {
    if out_types.is_null() {
        return OS_PARAM_ERR;
    }
    let Some(b) = cgobj::body::<CarbonPasteboard>(pb, pb_tid()) else { return OS_PARAM_ERR };
    let Some(it) = pb_item_at(b, item_id) else {
        unsafe { *out_types = std::ptr::null() };
        return BAD_PASTEBOARD_ITEM_ERR;
    };
    let arr = unsafe { objc::msg_send(it, "types", &[]) };
    if arr == 0 {
        unsafe { *out_types = cfx::arr(Vec::new()) };
    } else {
        unsafe { *out_types = cf::retain(arr as CFTypeRef) };
    }
    OS_NO_ERR
}

unsafe extern "C" fn pasteboard_copy_item_flavor_data(pb: CFTypeRef, item_id: usize, flavor: CFTypeRef, out_data: *mut CFTypeRef) -> i32 {
    if out_data.is_null() || flavor.is_null() {
        return OS_PARAM_ERR;
    }
    let Some(b) = cgobj::body::<CarbonPasteboard>(pb, pb_tid()) else { return OS_PARAM_ERR };
    let Some(it) = pb_item_at(b, item_id) else {
        unsafe { *out_data = std::ptr::null() };
        return BAD_PASTEBOARD_ITEM_ERR;
    };
    let d = unsafe { objc::msg_send(it, "dataForType:", &[flavor as u64]) };
    if d == 0 {
        unsafe { *out_data = std::ptr::null() };
        return BAD_PASTEBOARD_FLAVOR_ERR;
    }
    unsafe { *out_data = cf::retain(d as CFTypeRef) };
    OS_NO_ERR
}

unsafe extern "C" fn pasteboard_put_item_flavor(pb: CFTypeRef, _item_id: usize, flavor: CFTypeRef, data: CFTypeRef, _flags: u32) -> i32 {
    if flavor.is_null() || data.is_null() {
        return OS_PARAM_ERR;
    }
    let Some(b) = cgobj::body::<CarbonPasteboard>(pb, pb_tid()) else { return OS_PARAM_ERR };
    let ok = unsafe { objc::msg_send(b.nspb, "setData:forType:", &[data as u64, flavor as u64]) };
    if ok == 0 { OS_PARAM_ERR } else { OS_NO_ERR }
}

// ------------------------------------------------------------------ Spotlight Metadata (MDItem* + Linux xattr)

struct MdItem {
    path: PathBuf,
}
unsafe impl Send for MdItem {}
unsafe impl Sync for MdItem {}

fn md_tid() -> u16 {
    cg_type_id!(SLOT_MD_ITEM, md_destroy, md_eq, ptr_hash, md_desc)
}
fn md_destroy(p: CFTypeRef) {
    cgobj::free::<MdItem>(p);
}
fn md_eq(a: CFTypeRef, b: CFTypeRef) -> bool {
    match (cgobj::body::<MdItem>(a, md_tid()), cgobj::body::<MdItem>(b, md_tid())) {
        (Some(x), Some(y)) => x.path == y.path,
        _ => false,
    }
}
fn md_desc(p: CFTypeRef) -> String {
    cgobj::body::<MdItem>(p, md_tid())
        .map(|m| format!("<MDItem {}>", m.path.display()))
        .unwrap_or_else(|| "<MDItem>".into())
}

unsafe extern "C" fn md_get_type_id() -> usize {
    md_tid() as usize
}

fn xattr_get(path: &Path, name: &str) -> Option<Vec<u8>> {
    extern "C" {
        fn getxattr(path: *const c_char, name: *const c_char, value: *mut c_void, size: usize) -> isize;
    }
    let c_path = CString::new(path.to_str()?).ok()?;
    let c_name = CString::new(name).ok()?;
    let n = unsafe { getxattr(c_path.as_ptr(), c_name.as_ptr(), std::ptr::null_mut(), 0) };
    if n < 0 {
        return None;
    }
    let mut buf = vec![0u8; n as usize];
    let got = unsafe { getxattr(c_path.as_ptr(), c_name.as_ptr(), buf.as_mut_ptr() as *mut c_void, buf.len()) };
    if got < 0 {
        None
    } else {
        buf.truncate(got as usize);
        Some(buf)
    }
}

fn xattr_set(path: &Path, name: &str, val: Option<&[u8]>) -> bool {
    extern "C" {
        fn setxattr(path: *const c_char, name: *const c_char, value: *const c_void, size: usize, flags: c_int) -> c_int;
        fn removexattr(path: *const c_char, name: *const c_char) -> c_int;
    }
    let (Some(ps), Ok(c_name)) = (path.to_str(), CString::new(name)) else { return false };
    let Ok(c_path) = CString::new(ps) else { return false };
    match val {
        Some(bytes) => unsafe { setxattr(c_path.as_ptr(), c_name.as_ptr(), bytes.as_ptr() as *const c_void, bytes.len(), 0) == 0 },
        None => {
            let _ = unsafe { removexattr(c_path.as_ptr(), c_name.as_ptr()) };
            true
        }
    }
}

fn uti_for_path(path: &Path, is_dir: bool) -> &'static str {
    if is_dir {
        if path.extension().and_then(|s| s.to_str()) == Some("app") {
            return "com.apple.application-bundle";
        }
        return "public.folder";
    }
    match path.extension().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "txt" | "text" | "md" => "public.plain-text",
        "html" | "htm" => "public.html",
        "json" => "public.json",
        "xml" | "plist" => "public.xml",
        "pdf" => "com.adobe.pdf",
        "png" => "public.png",
        "jpg" | "jpeg" => "public.jpeg",
        "gif" => "com.compuserve.gif",
        "mp3" => "public.mp3",
        "mp4" | "m4v" => "public.mpeg-4",
        "wav" => "com.microsoft.waveform-audio",
        "zip" => "public.zip-archive",
        _ => "public.data",
    }
}

fn sys_time_to_cf_date(t: std::time::SystemTime) -> CFTypeRef {
    let secs = match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs_f64(),
        Err(e) => -e.duration().as_secs_f64(),
    };
    bridge::date_new(secs - CF_EPOCH_UNIX_OFFSET)
}

unsafe extern "C" fn md_item_create(_alloc: CFTypeRef, path: CFTypeRef) -> CFTypeRef {
    let Some(p) = cf_or_url_path(path) else { return std::ptr::null() };
    let pb = PathBuf::from(&p);
    if std::fs::metadata(&pb).is_err() {
        return std::ptr::null();
    }
    cgobj::adopt(md_tid(), MdItem { path: pb })
}

unsafe extern "C" fn md_item_create_with_url(alloc: CFTypeRef, url: CFTypeRef) -> CFTypeRef {
    unsafe { md_item_create(alloc, url) }
}

unsafe extern "C" fn md_item_copy_attribute(item: CFTypeRef, attr: CFTypeRef) -> CFTypeRef {
    let Some(m) = cgobj::body::<MdItem>(item, md_tid()) else { return std::ptr::null() };
    let Some(key) = cfx::text(attr) else { return std::ptr::null() };
    let Ok(meta) = std::fs::metadata(&m.path) else { return std::ptr::null() };
    match key.as_str() {
        "kMDItemPath" => cfx::s(&m.path.to_string_lossy()),
        "kMDItemFSName" | "kMDItemDisplayName" => {
            let name = m.path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            cfx::s(name)
        }
        "kMDItemFSSize" => cfx::int(meta.len() as i64),
        "kMDItemFSContentChangeDate" | "kMDItemContentModificationDate" => {
            meta.modified().map(sys_time_to_cf_date).unwrap_or(std::ptr::null())
        }
        "kMDItemFSCreationDate" | "kMDItemContentCreationDate" => {
            meta.created().or_else(|_| meta.modified()).map(sys_time_to_cf_date).unwrap_or(std::ptr::null())
        }
        "kMDItemContentType" => cfx::s(uti_for_path(&m.path, meta.is_dir())),
        "kMDItemWhereFroms" => {
            if let Some(raw) = xattr_get(&m.path, "user.obuntu.md.kMDItemWhereFroms") {
                let items: Vec<CFTypeRef> = String::from_utf8_lossy(&raw)
                    .lines()
                    .filter(|l| !l.is_empty())
                    .map(cfx::s)
                    .collect();
                if !items.is_empty() {
                    return cfx::arr(items);
                }
            }
            let mut urls = Vec::new();
            for xa in ["user.xdg.origin.url", "user.xdg.referrer.url"] {
                if let Some(b) = xattr_get(&m.path, xa) {
                    let u = String::from_utf8_lossy(&b).trim().to_string();
                    if !u.is_empty() {
                        urls.push(cfx::s(&u));
                    }
                }
            }
            if urls.is_empty() { std::ptr::null() } else { cfx::arr(urls) }
        }
        other => {
            let xa = format!("user.obuntu.md.{other}");
            let Some(bytes) = xattr_get(&m.path, &xa) else { return std::ptr::null() };
            let d = bridge::data_new(&bytes, false);
            let plist = bridge::plist_read(d, false);
            cf::release(d);
            if !plist.is_null() {
                plist
            } else {
                cfx::s(&String::from_utf8_lossy(&bytes))
            }
        }
    }
}

unsafe extern "C" fn md_item_copy_attributes(item: CFTypeRef, names: CFTypeRef) -> CFTypeRef {
    if cgobj::body::<MdItem>(item, md_tid()).is_none() || names.is_null() {
        return std::ptr::null();
    }
    let mut pairs = Vec::new();
    for k in bridge::arr_values(names) {
        let v = unsafe { md_item_copy_attribute(item, k) };
        if !v.is_null() {
            pairs.push((cf::retain(k), v));
        }
    }
    cfx::dict(pairs)
}

unsafe extern "C" fn md_item_copy_attribute_names(item: CFTypeRef) -> CFTypeRef {
    let Some(m) = cgobj::body::<MdItem>(item, md_tid()) else { return std::ptr::null() };
    let mut names = vec![
        cfx::s("kMDItemPath"),
        cfx::s("kMDItemFSName"),
        cfx::s("kMDItemDisplayName"),
        cfx::s("kMDItemFSSize"),
        cfx::s("kMDItemFSContentChangeDate"),
        cfx::s("kMDItemFSCreationDate"),
        cfx::s("kMDItemContentType"),
    ];
    if xattr_get(&m.path, "user.xdg.origin.url").is_some() || xattr_get(&m.path, "user.obuntu.md.kMDItemWhereFroms").is_some() {
        names.push(cfx::s("kMDItemWhereFroms"));
    }
    cfx::arr(names)
}

unsafe extern "C" fn md_item_set_attribute(item: CFTypeRef, attr: CFTypeRef, value: CFTypeRef) -> u8 {
    let Some(m) = cgobj::body::<MdItem>(item, md_tid()) else { return 0 };
    let Some(key) = cfx::text(attr) else { return 0 };
    if key == "kMDItemWhereFroms" {
        if value.is_null() {
            let _ = xattr_set(&m.path, "user.xdg.origin.url", None);
            let _ = xattr_set(&m.path, "user.xdg.referrer.url", None);
            return u8::from(xattr_set(&m.path, "user.obuntu.md.kMDItemWhereFroms", None));
        }
        let mut urls = Vec::new();
        if let Some(s) = cfx::text(value) {
            if !s.is_empty() {
                urls.push(s);
            }
        } else {
            for elem in bridge::arr_values(value) {
                if let Some(s) = cfx::text(elem) {
                    if !s.is_empty() {
                        urls.push(s);
                    }
                }
            }
        }
        let mut ok = true;
        if let Some(u0) = urls.first() {
            ok &= xattr_set(&m.path, "user.xdg.origin.url", Some(u0.as_bytes()));
        } else {
            let _ = xattr_set(&m.path, "user.xdg.origin.url", None);
        }
        if let Some(u1) = urls.get(1) {
            ok &= xattr_set(&m.path, "user.xdg.referrer.url", Some(u1.as_bytes()));
        } else {
            let _ = xattr_set(&m.path, "user.xdg.referrer.url", None);
        }
        let joined = urls.join("\n");
        ok &= xattr_set(&m.path, "user.obuntu.md.kMDItemWhereFroms", Some(joined.as_bytes()));
        return u8::from(ok);
    }
    let xa = format!("user.obuntu.md.{key}");
    if value.is_null() {
        return u8::from(xattr_set(&m.path, &xa, None));
    }
    let d = bridge::plist_write(value, 100); // XML plist
    if !d.is_null() {
        let bytes = bridge::data_bytes(d).unwrap_or_default();
        cf::release(d);
        return u8::from(xattr_set(&m.path, &xa, Some(&bytes)));
    }
    if let Some(s) = cfx::text(value) {
        return u8::from(xattr_set(&m.path, &xa, Some(s.as_bytes())));
    }
    0
}

// ------------------------------------------------------------------ Launch Services & LSSharedFileList

fn mime_for_uti(uti: &str) -> Option<&'static str> {
    Some(match uti {
        "public.html" => "text/html",
        "public.plain-text" | "public.utf8-plain-text" | "public.text" => "text/plain",
        "public.json" => "application/json",
        "public.xml" => "application/xml",
        "com.adobe.pdf" => "application/pdf",
        "public.png" => "image/png",
        "public.jpeg" => "image/jpeg",
        "com.compuserve.gif" => "image/gif",
        "public.mp3" => "audio/mpeg",
        "public.mpeg-4" => "video/mp4",
        "com.microsoft.waveform-audio" => "audio/wav",
        "public.zip-archive" => "application/zip",
        "public.folder" => "inode/directory",
        _ => return None,
    })
}

fn xdg_config_home() -> PathBuf {
    if let Ok(p) = std::env::var("OBUNTU_MAC_XDG_CONFIG_DIR") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    if let Ok(p) = std::env::var("XDG_CONFIG_HOME") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/home".into());
    PathBuf::from(home).join(".config")
}

fn lookup_mime_default_handler(mime: &str) -> Option<String> {
    let candidates = [
        xdg_config_home().join("mimeapps.list"),
        PathBuf::from("/etc/xdg/mimeapps.list"),
        PathBuf::from("/usr/share/applications/mimeapps.list"),
        PathBuf::from("/usr/share/applications/gnome-mimeapps.list"),
        PathBuf::from("/usr/share/applications/mimeinfo.cache"),
    ];
    for file in &candidates {
        if let Ok(text) = std::fs::read_to_string(file) {
            for line in text.lines() {
                let l = line.trim();
                if l.starts_with('[') || l.starts_with('#') || l.is_empty() {
                    continue;
                }
                if let Some((k, v)) = l.split_once('=') {
                    if k.trim().eq_ignore_ascii_case(mime) {
                        if let Some(first) = v.split(';').map(str::trim).find(|s| !s.is_empty()) {
                            return Some(first.trim_end_matches(".desktop").to_string());
                        }
                    }
                }
            }
        }
    }
    let out = Command::new("xdg-mime")
        .args(["query", "default", mime])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then(|| s.trim_end_matches(".desktop").to_string())
}

unsafe extern "C" fn ls_copy_default_role_handler(content_type: CFTypeRef, _role: u32) -> CFTypeRef {
    let Some(uti) = cfx::text(content_type) else { return std::ptr::null() };
    let mime = if uti.contains('/') {
        uti
    } else if let Some(m) = mime_for_uti(&uti) {
        m.to_string()
    } else {
        return std::ptr::null();
    };
    match lookup_mime_default_handler(&mime) {
        Some(id) => cfx::s(&id),
        None => std::ptr::null(),
    }
}

unsafe extern "C" fn ls_copy_default_handler_for_scheme(scheme: CFTypeRef) -> CFTypeRef {
    let Some(sc) = cfx::text(scheme) else { return std::ptr::null() };
    let mime = format!("x-scheme-handler/{}", sc.trim().to_ascii_lowercase());
    match lookup_mime_default_handler(&mime) {
        Some(id) => cfx::s(&id),
        None => std::ptr::null(),
    }
}

unsafe extern "C" fn ls_register_url(url: CFTypeRef, _update: u8) -> i32 {
    let Some(p) = cf_or_url_path(url) else { return OS_PARAM_ERR };
    if Path::new(&p).exists() { OS_NO_ERR } else { LS_NOT_AN_APP_ERR }
}

#[derive(Clone, Debug)]
struct SharedItemEntry {
    id: u32,
    url: String,
    name: String,
    hidden: bool,
    backing_file: Option<PathBuf>,
}

struct SharedFileList {
    kind: String,
    seed: AtomicU32,
    next_id: AtomicU32,
    items: Mutex<Vec<SharedItemEntry>>,
}

struct SharedFileItem {
    entry: SharedItemEntry,
}

fn sfl_tid() -> u16 {
    cg_type_id!(SLOT_SHARED_LIST, sfl_destroy, ptr_eq, ptr_hash, sfl_desc)
}
fn sfl_destroy(p: CFTypeRef) {
    cgobj::free::<SharedFileList>(p);
}
fn sfl_desc(p: CFTypeRef) -> String {
    cgobj::body::<SharedFileList>(p, sfl_tid())
        .map(|l| format!("<LSSharedFileList {}>", l.kind))
        .unwrap_or_else(|| "<LSSharedFileList>".into())
}

fn sfi_tid() -> u16 {
    cg_type_id!(SLOT_SHARED_ITEM, sfi_destroy, ptr_eq, ptr_hash, sfi_desc)
}
fn sfi_destroy(p: CFTypeRef) {
    cgobj::free::<SharedFileItem>(p);
}
fn sfi_desc(p: CFTypeRef) -> String {
    cgobj::body::<SharedFileItem>(p, sfi_tid())
        .map(|i| format!("<LSSharedFileListItem {}>", i.entry.name))
        .unwrap_or_else(|| "<LSSharedFileListItem>".into())
}

unsafe extern "C" fn sfl_get_type_id() -> usize {
    sfl_tid() as usize
}
unsafe extern "C" fn sfi_get_type_id() -> usize {
    sfi_tid() as usize
}

fn unquote_exec_first(exec: &str) -> String {
    let s = exec.trim();
    if let Some(rest) = s.strip_prefix('"') {
        rest.split('"').next().unwrap_or("").to_string()
    } else {
        s.split_whitespace().next().unwrap_or("").to_string()
    }
}

fn load_shared_entries(kind: &str, next_id: &AtomicU32) -> Vec<SharedItemEntry> {
    let mut out = Vec::new();
    if kind.contains("LoginItems") {
        let dir = xdg_config_home().join("autostart");
        if let Ok(rd) = std::fs::read_dir(&dir) {
            let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().and_then(|s| s.to_str()) == Some("desktop")).collect();
            paths.sort();
            for p in paths {
                let Ok(text) = std::fs::read_to_string(&p) else { continue };
                let mut name = String::new();
                let mut exec = String::new();
                let mut hidden = false;
                let mut disabled = false;
                for line in text.lines() {
                    let l = line.trim();
                    if let Some(v) = l.strip_prefix("Name=") {
                        if name.is_empty() {
                            name = v.trim().to_string();
                        }
                    } else if let Some(v) = l.strip_prefix("Exec=") {
                        exec = unquote_exec_first(v);
                    } else if l.eq_ignore_ascii_case("Hidden=true") || l.eq_ignore_ascii_case("X-GNOME-Autostart-enabled=false") {
                        disabled = true;
                    } else if l.eq_ignore_ascii_case("X-Obuntu-LoginHidden=true") {
                        hidden = true;
                    }
                }
                if disabled || exec.is_empty() {
                    continue;
                }
                let url = if exec.starts_with('/') {
                    format!("file://{exec}")
                } else {
                    format!("file:///usr/bin/{exec}")
                };
                if name.is_empty() {
                    name = Path::new(&exec).file_name().and_then(|s| s.to_str()).unwrap_or("Item").to_string();
                }
                out.push(SharedItemEntry {
                    id: next_id.fetch_add(1, Ordering::Relaxed),
                    url,
                    name,
                    hidden,
                    backing_file: Some(p),
                });
            }
        }
    } else if kind.contains("Favorite") {
        let bm = xdg_config_home().join("gtk-3.0/bookmarks");
        if let Ok(text) = std::fs::read_to_string(&bm) {
            for line in text.lines() {
                let l = line.trim();
                if l.is_empty() {
                    continue;
                }
                let (url, label) = match l.split_once(' ') {
                    Some((u, n)) => (u.trim().to_string(), n.trim().to_string()),
                    None => {
                        let name = Path::new(l.trim_start_matches("file://"))
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or(l)
                            .to_string();
                        (l.to_string(), name)
                    }
                };
                out.push(SharedItemEntry {
                    id: next_id.fetch_add(1, Ordering::Relaxed),
                    url,
                    name: label,
                    hidden: false,
                    backing_file: None,
                });
            }
        }
    }
    out
}

fn save_bookmarks_if_favorite(kind: &str, items: &[SharedItemEntry]) {
    if !kind.contains("Favorite") {
        return;
    }
    let bm = xdg_config_home().join("gtk-3.0/bookmarks");
    if let Some(parent) = bm.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut body = String::new();
    for it in items {
        body.push_str(&it.url);
        if !it.name.is_empty() {
            body.push(' ');
            body.push_str(&it.name);
        }
        body.push('\n');
    }
    let _ = std::fs::write(bm, body);
}

unsafe extern "C" fn ls_shared_list_create(_alloc: CFTypeRef, list_type: CFTypeRef, _opts: CFTypeRef) -> CFTypeRef {
    let kind = cfx::text(list_type).unwrap_or_else(|| "com.apple.LSSharedFileList.FavoriteItems".into());
    let next_id = AtomicU32::new(1);
    let initial = load_shared_entries(&kind, &next_id);
    cgobj::adopt(
        sfl_tid(),
        SharedFileList {
            kind,
            seed: AtomicU32::new(1),
            next_id,
            items: Mutex::new(initial),
        },
    )
}

unsafe extern "C" fn ls_shared_list_get_seed(list: CFTypeRef) -> u32 {
    cgobj::body::<SharedFileList>(list, sfl_tid()).map(|l| l.seed.load(Ordering::Acquire)).unwrap_or(0)
}

unsafe extern "C" fn ls_shared_list_copy_snapshot(list: CFTypeRef, out_seed: *mut u32) -> CFTypeRef {
    let Some(l) = cgobj::body::<SharedFileList>(list, sfl_tid()) else { return std::ptr::null() };
    let entries = l.items.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if !out_seed.is_null() {
        unsafe { *out_seed = l.seed.load(Ordering::Acquire) };
    }
    let objs: Vec<CFTypeRef> = entries
        .into_iter()
        .map(|entry| cgobj::adopt(sfi_tid(), SharedFileItem { entry }))
        .collect();
    cfx::arr(objs)
}

unsafe extern "C" fn ls_shared_list_insert_url(
    list: CFTypeRef,
    _insert_after: CFTypeRef,
    display_name: CFTypeRef,
    _icon: CFTypeRef,
    url: CFTypeRef,
    set_props: CFTypeRef,
    _clear_props: CFTypeRef,
) -> CFTypeRef {
    let Some(l) = cgobj::body::<SharedFileList>(list, sfl_tid()) else { return std::ptr::null() };
    let Some(fs_path) = cf_or_url_path(url) else { return std::ptr::null() };
    let name = cfx::text(display_name).unwrap_or_else(|| {
        Path::new(&fs_path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Application")
            .to_string()
    });
    let hidden = if set_props.is_null() {
        false
    } else {
        let v = cfx::dict_get_str(set_props, "com.apple.loginitem.HideOnLaunch");
        !v.is_null() && bridge::num_as_i64(v).unwrap_or(0) != 0
    };
    let mut backing_file = None;
    if l.kind.contains("LoginItems") {
        let dir = xdg_config_home().join("autostart");
        if std::fs::create_dir_all(&dir).is_ok() {
            let slug: String = name
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c.to_ascii_lowercase() } else { '-' })
                .collect();
            let desktop_path = dir.join(format!("obuntu-mac-{slug}.desktop"));
            let escaped = fs_path.replace('"', "\\\"");
            let content = format!(
                "[Desktop Entry]\nType=Application\nName={name}\nExec=\"{escaped}\"\nTerminal=false\nX-Obuntu-LoginHidden={}\n",
                if hidden { "true" } else { "false" }
            );
            if std::fs::write(&desktop_path, content).is_ok() {
                backing_file = Some(desktop_path);
            }
        }
    }
    let entry = SharedItemEntry {
        id: l.next_id.fetch_add(1, Ordering::Relaxed),
        url: format!("file://{fs_path}"),
        name,
        hidden,
        backing_file,
    };
    {
        let mut g = l.items.lock().unwrap_or_else(|e| e.into_inner());
        g.push(entry.clone());
        save_bookmarks_if_favorite(&l.kind, &g);
    }
    l.seed.fetch_add(1, Ordering::AcqRel);
    cgobj::adopt(sfi_tid(), SharedFileItem { entry })
}

unsafe extern "C" fn ls_shared_list_item_remove(list: CFTypeRef, item: CFTypeRef) -> i32 {
    let (Some(l), Some(it)) = (
        cgobj::body::<SharedFileList>(list, sfl_tid()),
        cgobj::body::<SharedFileItem>(item, sfi_tid()),
    ) else {
        return OS_PARAM_ERR;
    };
    let mut g = l.items.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = g.iter().position(|e| e.id == it.entry.id || e.url == it.entry.url) {
        let removed = g.remove(pos);
        if let Some(p) = removed.backing_file {
            if p.file_name().and_then(|s| s.to_str()).map(|n| n.starts_with("obuntu-mac-")).unwrap_or(false) {
                let _ = std::fs::remove_file(p);
            }
        }
        save_bookmarks_if_favorite(&l.kind, &g);
        l.seed.fetch_add(1, Ordering::AcqRel);
        OS_NO_ERR
    } else {
        OS_PARAM_ERR
    }
}

unsafe extern "C" fn ls_shared_list_item_copy_resolved_url(item: CFTypeRef, _flags: u32, out_err: *mut CFTypeRef) -> CFTypeRef {
    if !out_err.is_null() {
        unsafe { *out_err = std::ptr::null() };
    }
    let Some(it) = cgobj::body::<SharedFileItem>(item, sfi_tid()) else { return std::ptr::null() };
    let path = it.entry.url.strip_prefix("file://").unwrap_or(&it.entry.url);
    let s = cfx::s(path);
    let u = bridge::url_from_path(s, Path::new(path).is_dir());
    cf::release(s);
    u
}

unsafe extern "C" fn ls_shared_list_item_resolve(item: CFTypeRef, flags: u32, out_url: *mut CFTypeRef, _out_ref: *mut u8) -> i32 {
    if out_url.is_null() {
        return OS_PARAM_ERR;
    }
    let u = unsafe { ls_shared_list_item_copy_resolved_url(item, flags, std::ptr::null_mut()) };
    unsafe { *out_url = u };
    if u.is_null() { OS_PARAM_ERR } else { OS_NO_ERR }
}

unsafe extern "C" fn ls_shared_list_item_copy_display_name(item: CFTypeRef) -> CFTypeRef {
    cgobj::body::<SharedFileItem>(item, sfi_tid()).map(|i| cfx::s(&i.entry.name)).unwrap_or(std::ptr::null())
}

unsafe extern "C" fn ls_shared_list_item_get_id(item: CFTypeRef) -> u32 {
    cgobj::body::<SharedFileItem>(item, sfi_tid()).map(|i| i.entry.id).unwrap_or(0)
}

unsafe extern "C" fn ls_shared_list_item_copy_property(item: CFTypeRef, prop: CFTypeRef) -> CFTypeRef {
    let Some(it) = cgobj::body::<SharedFileItem>(item, sfi_tid()) else { return std::ptr::null() };
    match cfx::text(prop).unwrap_or_default().as_str() {
        "com.apple.loginitem.HideOnLaunch" => cfx::boolean(it.entry.hidden),
        _ => std::ptr::null(),
    }
}

// ------------------------------------------------------------------ MediaAccessibility (MACaptionAppearance*)

const MA_BEHAVIOR_USE_VALUE: i64 = 1;

fn ma_write_behavior(out: *mut i64) {
    if !out.is_null() {
        unsafe { *out = MA_BEHAVIOR_USE_VALUE };
    }
}

fn ma_pref_f64(key: &str) -> Option<f64> {
    let app = cfx::s("com.apple.mediaaccessibility");
    let k = cfx::s(key);
    let copy_fn: Option<unsafe extern "C" fn(CFTypeRef, CFTypeRef) -> CFTypeRef> =
        crate::frameworks::corefoundation::resolve("_CFPreferencesCopyAppValue").map(|a| unsafe { std::mem::transmute(a) });
    let v = copy_fn.map(|f| unsafe { f(k, app) }).unwrap_or(std::ptr::null());
    cf::release(k);
    cf::release(app);
    if v.is_null() {
        return None;
    }
    let res = bridge::num_as_f64(v);
    cf::release(v);
    res
}

fn ma_pref_rgba(key: &str) -> Option<(f64, f64, f64, f64)> {
    let app = cfx::s("com.apple.mediaaccessibility");
    let k = cfx::s(key);
    let copy_fn: Option<unsafe extern "C" fn(CFTypeRef, CFTypeRef) -> CFTypeRef> =
        crate::frameworks::corefoundation::resolve("_CFPreferencesCopyAppValue").map(|a| unsafe { std::mem::transmute(a) });
    let v = copy_fn.map(|f| unsafe { f(k, app) }).unwrap_or(std::ptr::null());
    cf::release(k);
    cf::release(app);
    if v.is_null() {
        return None;
    }
    let vals = bridge::arr_values(v);
    let out = if vals.len() >= 3 {
        Some((
            bridge::num_as_f64(vals[0]).unwrap_or(1.0),
            bridge::num_as_f64(vals[1]).unwrap_or(1.0),
            bridge::num_as_f64(vals[2]).unwrap_or(1.0),
            vals.get(3).and_then(|x| bridge::num_as_f64(*x)).unwrap_or(1.0),
        ))
    } else {
        None
    };
    cf::release(v);
    out
}

unsafe extern "C" fn ma_get_fg_opacity(_domain: i64, behavior: *mut i64) -> f64 {
    ma_write_behavior(behavior);
    ma_pref_f64("MACaptionForegroundOpacity").unwrap_or(1.0).clamp(0.0, 1.0)
}
unsafe extern "C" fn ma_get_bg_opacity(_domain: i64, behavior: *mut i64) -> f64 {
    ma_write_behavior(behavior);
    ma_pref_f64("MACaptionBackgroundOpacity").unwrap_or(0.75).clamp(0.0, 1.0)
}
unsafe extern "C" fn ma_get_win_opacity(_domain: i64, behavior: *mut i64) -> f64 {
    ma_write_behavior(behavior);
    ma_pref_f64("MACaptionWindowOpacity").unwrap_or(0.0).clamp(0.0, 1.0)
}
unsafe extern "C" fn ma_get_corner_radius(_domain: i64, behavior: *mut i64) -> f64 {
    ma_write_behavior(behavior);
    ma_pref_f64("MACaptionWindowRoundedCornerRadius").unwrap_or(6.0).max(0.0)
}
unsafe extern "C" fn ma_get_rel_char_size(_domain: i64, behavior: *mut i64) -> f64 {
    ma_write_behavior(behavior);
    ma_pref_f64("MACaptionRelativeCharacterSize").unwrap_or(1.0).clamp(0.25, 4.0)
}
unsafe extern "C" fn ma_get_text_edge_style(_domain: i64, behavior: *mut i64) -> i64 {
    ma_write_behavior(behavior);
    ma_pref_f64("MACaptionTextEdgeStyle").map(|v| v as i64).unwrap_or(2) // DropShadow = 2
}
unsafe extern "C" fn ma_copy_fg_color(_domain: i64, behavior: *mut i64) -> CFTypeRef {
    ma_write_behavior(behavior);
    let (r, g, b, a) = ma_pref_rgba("MACaptionForegroundColor").unwrap_or((1.0, 1.0, 1.0, 1.0));
    unsafe { cgcolor::CGColorCreateGenericRGB(r, g, b, a) }
}
unsafe extern "C" fn ma_copy_bg_color(_domain: i64, behavior: *mut i64) -> CFTypeRef {
    ma_write_behavior(behavior);
    let (r, g, b, a) = ma_pref_rgba("MACaptionBackgroundColor").unwrap_or((0.0, 0.0, 0.0, 0.75));
    unsafe { cgcolor::CGColorCreateGenericRGB(r, g, b, a) }
}
unsafe extern "C" fn ma_copy_win_color(_domain: i64, behavior: *mut i64) -> CFTypeRef {
    ma_write_behavior(behavior);
    let (r, g, b, a) = ma_pref_rgba("MACaptionWindowColor").unwrap_or((0.0, 0.0, 0.0, 0.0));
    unsafe { cgcolor::CGColorCreateGenericRGB(r, g, b, a) }
}
unsafe extern "C" fn ma_copy_font_desc(_domain: i64, behavior: *mut i64, style: i64) -> CFTypeRef {
    ma_write_behavior(behavior);
    let family = match style {
        2 | 4 => "DejaVu Sans Mono",
        1 | 3 => "DejaVu Serif",
        _ => "DejaVu Sans",
    };
    let scale = ma_pref_f64("MACaptionRelativeCharacterSize").unwrap_or(1.0).clamp(0.5, 4.0);
    let n = cfx::s(family);
    let desc = unsafe { ct::CTFontDescriptorCreateWithNameAndSize(n, 16.0 * scale) };
    cf::release(n);
    desc
}

// ------------------------------------------------------------------ Carbon Event Manager & Process Manager

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct EventTypeSpec {
    event_class: u32,
    event_kind: u32,
}

#[derive(Clone)]
struct CarbonParam {
    name: u32,
    ty: u32,
    bytes: Vec<u8>,
}

struct CarbonEvent {
    class: u32,
    kind: u32,
    when: f64,
    retain: u32,
    params: Vec<CarbonParam>,
}

#[derive(Clone)]
struct CarbonHandler {
    id: usize,
    target: usize,
    proc_fn: usize,
    user_data: usize,
    types: Vec<EventTypeSpec>,
}

struct CarbonEventSystem {
    events: HashMap<usize, CarbonEvent>,
    handlers: Vec<CarbonHandler>,
    queue: VecDeque<usize>,
}

const TARGET_APPLICATION: usize = 1;
const TARGET_DISPATCHER: usize = 2;
const QUEUE_MAIN: usize = 1;

static NEXT_CARBON_ID: AtomicU64 = AtomicU64::new(0x1000);
static SECURE_INPUT_COUNT: AtomicU32 = AtomicU32::new(0);

fn carbon_sys() -> &'static (Mutex<CarbonEventSystem>, Condvar) {
    static SYS: OnceLock<(Mutex<CarbonEventSystem>, Condvar)> = OnceLock::new();
    SYS.get_or_init(|| {
        (
            Mutex::new(CarbonEventSystem {
                events: HashMap::new(),
                handlers: Vec::new(),
                queue: VecDeque::new(),
            }),
            Condvar::new(),
        )
    })
}

struct CallChainFrame {
    event: usize,
    remaining: Vec<(usize, usize)>, // (proc_fn, user_data)
}

thread_local! {
    static CALL_STACK: RefCell<Vec<CallChainFrame>> = const { RefCell::new(Vec::new()) };
}

fn monotonic_event_time() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

unsafe extern "C" fn get_application_event_target() -> usize {
    TARGET_APPLICATION
}
unsafe extern "C" fn get_event_dispatcher_target() -> usize {
    TARGET_DISPATCHER
}
unsafe extern "C" fn get_main_event_queue() -> usize {
    QUEUE_MAIN
}
unsafe extern "C" fn get_current_event_queue() -> usize {
    QUEUE_MAIN
}
unsafe extern "C" fn get_current_event_time() -> f64 {
    monotonic_event_time()
}

unsafe extern "C" fn create_event(
    _alloc: CFTypeRef,
    class: u32,
    kind: u32,
    when: f64,
    _attrs: u32,
    out_event: *mut usize,
) -> i32 {
    if out_event.is_null() {
        return OS_PARAM_ERR;
    }
    let id = NEXT_CARBON_ID.fetch_add(1, Ordering::Relaxed) as usize;
    let ts = if when > 0.0 { when } else { monotonic_event_time() };
    let (lock, _) = carbon_sys();
    lock.lock().unwrap_or_else(|e| e.into_inner()).events.insert(
        id,
        CarbonEvent {
            class,
            kind,
            when: ts,
            retain: 1,
            params: Vec::new(),
        },
    );
    unsafe { *out_event = id };
    OS_NO_ERR
}

unsafe extern "C" fn retain_event(ev: usize) -> usize {
    let (lock, _) = carbon_sys();
    if let Some(e) = lock.lock().unwrap_or_else(|e| e.into_inner()).events.get_mut(&ev) {
        e.retain = e.retain.saturating_add(1);
        ev
    } else {
        0
    }
}

unsafe extern "C" fn release_event(ev: usize) -> i32 {
    if ev == 0 {
        return OS_NO_ERR;
    }
    let (lock, _) = carbon_sys();
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = g.events.get_mut(&ev) {
        if e.retain > 1 {
            e.retain -= 1;
        } else {
            g.events.remove(&ev);
        }
    }
    OS_NO_ERR
}

unsafe extern "C" fn get_event_class(ev: usize) -> u32 {
    let (lock, _) = carbon_sys();
    lock.lock().unwrap_or_else(|e| e.into_inner()).events.get(&ev).map(|e| e.class).unwrap_or(0)
}

unsafe extern "C" fn get_event_kind(ev: usize) -> u32 {
    let (lock, _) = carbon_sys();
    lock.lock().unwrap_or_else(|e| e.into_inner()).events.get(&ev).map(|e| e.kind).unwrap_or(0)
}

unsafe extern "C" fn get_event_time(ev: usize) -> f64 {
    let (lock, _) = carbon_sys();
    lock.lock().unwrap_or_else(|e| e.into_inner()).events.get(&ev).map(|e| e.when).unwrap_or(0.0)
}

unsafe extern "C" fn set_event_parameter(
    ev: usize,
    name: u32,
    ty: u32,
    size: usize,
    data: *const u8,
) -> i32 {
    if (size > 0 && data.is_null()) || size > (16 << 20) {
        return OS_PARAM_ERR;
    }
    let bytes = if size == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(data, size) }.to_vec()
    };
    let (lock, _) = carbon_sys();
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    let Some(e) = g.events.get_mut(&ev) else { return OS_PARAM_ERR };
    if let Some(p) = e.params.iter_mut().find(|p| p.name == name) {
        p.ty = ty;
        p.bytes = bytes;
    } else {
        e.params.push(CarbonParam { name, ty, bytes });
    }
    OS_NO_ERR
}

unsafe extern "C" fn get_event_parameter(
    ev: usize,
    name: u32,
    _desired_type: u32,
    out_actual_type: *mut u32,
    buf_size: usize,
    out_actual_size: *mut usize,
    out_buf: *mut u8,
) -> i32 {
    let (lock, _) = carbon_sys();
    let g = lock.lock().unwrap_or_else(|e| e.into_inner());
    let Some(e) = g.events.get(&ev) else { return EVENT_PARAMETER_NOT_FOUND };
    let Some(p) = e.params.iter().find(|p| p.name == name) else { return EVENT_PARAMETER_NOT_FOUND };
    if !out_actual_type.is_null() {
        unsafe { *out_actual_type = p.ty };
    }
    if !out_actual_size.is_null() {
        unsafe { *out_actual_size = p.bytes.len() };
    }
    if !out_buf.is_null() && buf_size > 0 {
        let n = buf_size.min(p.bytes.len());
        unsafe { std::ptr::copy_nonoverlapping(p.bytes.as_ptr(), out_buf, n) };
    }
    OS_NO_ERR
}

unsafe extern "C" fn install_event_handler(
    target: usize,
    handler_proc: usize,
    num_types: usize,
    list: *const EventTypeSpec,
    user_data: usize,
    out_ref: *mut usize,
) -> i32 {
    if handler_proc == 0 || (num_types > 0 && list.is_null()) {
        return OS_PARAM_ERR;
    }
    let types = if num_types == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(list, num_types.min(4096)) }.to_vec()
    };
    let id = NEXT_CARBON_ID.fetch_add(1, Ordering::Relaxed) as usize;
    let tgt = if target == 0 { TARGET_APPLICATION } else { target };
    let (lock, _) = carbon_sys();
    lock.lock().unwrap_or_else(|e| e.into_inner()).handlers.push(CarbonHandler {
        id,
        target: tgt,
        proc_fn: handler_proc,
        user_data,
        types,
    });
    if !out_ref.is_null() {
        unsafe { *out_ref = id };
    }
    OS_NO_ERR
}

unsafe extern "C" fn remove_event_handler(handler_ref: usize) -> i32 {
    let (lock, _) = carbon_sys();
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = g.handlers.iter().position(|h| h.id == handler_ref) {
        g.handlers.remove(pos);
        OS_NO_ERR
    } else {
        OS_PARAM_ERR
    }
}

unsafe extern "C" fn add_event_types_to_handler(
    handler_ref: usize,
    num_types: usize,
    list: *const EventTypeSpec,
) -> i32 {
    if num_types > 0 && list.is_null() {
        return OS_PARAM_ERR;
    }
    let add = if num_types == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(list, num_types.min(4096)) }
    };
    let (lock, _) = carbon_sys();
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    let Some(h) = g.handlers.iter_mut().find(|h| h.id == handler_ref) else {
        return OS_PARAM_ERR;
    };
    for &spec in add {
        if !h.types.iter().any(|t| t.event_class == spec.event_class && t.event_kind == spec.event_kind) {
            h.types.push(spec);
        }
    }
    OS_NO_ERR
}

unsafe extern "C" fn remove_event_types_from_handler(
    handler_ref: usize,
    num_types: usize,
    list: *const EventTypeSpec,
) -> i32 {
    if num_types > 0 && list.is_null() {
        return OS_PARAM_ERR;
    }
    let rem = if num_types == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(list, num_types.min(4096)) }
    };
    let (lock, _) = carbon_sys();
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    let Some(h) = g.handlers.iter_mut().find(|h| h.id == handler_ref) else {
        return OS_PARAM_ERR;
    };
    for spec in rem {
        h.types.retain(|t| !(t.event_class == spec.event_class && t.event_kind == spec.event_kind));
    }
    OS_NO_ERR
}

unsafe extern "C" fn send_event_to_event_target(ev: usize, target: usize) -> i32 {
    let tgt = if target == 0 { TARGET_APPLICATION } else { target };
    let chain: Vec<(usize, usize)> = {
        let (lock, _) = carbon_sys();
        let g = lock.lock().unwrap_or_else(|e| e.into_inner());
        let Some(e) = g.events.get(&ev) else { return OS_PARAM_ERR };
        let (ec, ek) = (e.class, e.kind);
        // Most-recently-installed handler runs first in Carbon (`CallNextEventHandler` walks down).
        g.handlers
            .iter()
            .rev()
            .filter(|h| {
                (h.target == tgt || tgt == TARGET_DISPATCHER)
                    && (h.types.is_empty() || h.types.iter().any(|t| t.event_class == ec && t.event_kind == ek))
            })
            .map(|h| (h.proc_fn, h.user_data))
            .collect()
    };
    let Some(&(first_proc, first_ud)) = chain.first() else {
        return EVENT_NOT_HANDLED;
    };
    let call_ref = NEXT_CARBON_ID.fetch_add(1, Ordering::Relaxed) as usize;
    CALL_STACK.with(|st| {
        st.borrow_mut().push(CallChainFrame {
            event: ev,
            remaining: chain[1..].to_vec(),
        });
    });
    type HandlerFn = unsafe extern "C" fn(usize, usize, usize) -> i32;
    let f: HandlerFn = unsafe { std::mem::transmute(first_proc) };
    let rc = unsafe { f(call_ref, ev, first_ud) };
    CALL_STACK.with(|st| {
        st.borrow_mut().pop();
    });
    rc
}

unsafe extern "C" fn call_next_event_handler(call_ref: usize, ev: usize) -> i32 {
    let next = CALL_STACK.with(|st| {
        let mut s = st.borrow_mut();
        let frame = s.last_mut()?;
        if frame.remaining.is_empty() {
            None
        } else {
            let pair = frame.remaining.remove(0);
            let event = if ev != 0 { ev } else { frame.event };
            Some((pair.0, pair.1, event))
        }
    });
    let Some((proc_fn, ud, event)) = next else {
        return EVENT_NOT_HANDLED;
    };
    type HandlerFn = unsafe extern "C" fn(usize, usize, usize) -> i32;
    let f: HandlerFn = unsafe { std::mem::transmute(proc_fn) };
    unsafe { f(call_ref, event, ud) }
}

unsafe extern "C" fn post_event_to_queue(_queue: usize, ev: usize, _priority: i16) -> i32 {
    let (lock, cv) = carbon_sys();
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    let Some(e) = g.events.get_mut(&ev) else { return OS_PARAM_ERR };
    e.retain = e.retain.saturating_add(1);
    g.queue.push_back(ev);
    cv.notify_all();
    OS_NO_ERR
}

fn event_matches(e: &CarbonEvent, specs: &[EventTypeSpec]) -> bool {
    specs.is_empty() || specs.iter().any(|t| t.event_class == e.class && t.event_kind == e.kind)
}

unsafe extern "C" fn receive_next_event(
    num_types: usize,
    list: *const EventTypeSpec,
    in_timeout: f64,
    in_pull_event: u8,
    out_event: *mut usize,
) -> i32 {
    if !out_event.is_null() {
        unsafe { *out_event = 0 };
    }
    if num_types > 0 && list.is_null() {
        return OS_PARAM_ERR;
    }
    let specs: &[EventTypeSpec] = if num_types == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(list, num_types.min(4096)) }
    };
    let deadline = if in_timeout <= 0.0 {
        Some(Instant::now())
    } else if in_timeout.is_finite() && in_timeout < 86_400.0 * 365.0 {
        Some(Instant::now() + Duration::from_secs_f64(in_timeout))
    } else {
        None
    };
    let (lock, cv) = carbon_sys();
    let mut g = lock.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let found_idx = g.queue.iter().position(|id| g.events.get(id).map(|e| event_matches(e, specs)).unwrap_or(false));
        if let Some(idx) = found_idx {
            let ev_id = if in_pull_event != 0 {
                g.queue.remove(idx).unwrap()
            } else {
                let id = g.queue[idx];
                if let Some(e) = g.events.get_mut(&id) {
                    e.retain = e.retain.saturating_add(1);
                }
                id
            };
            if !out_event.is_null() {
                unsafe { *out_event = ev_id };
            }
            return OS_NO_ERR;
        }
        match deadline {
            Some(dl) => {
                let now = Instant::now();
                if now >= dl {
                    return EVENT_LOOP_TIMED_OUT;
                }
                let (ng, res) = cv.wait_timeout(g, dl - now).unwrap_or_else(|e| e.into_inner());
                g = ng;
                if res.timed_out() {
                    // Re-check once before returning timeout.
                    let retry = g.queue.iter().position(|id| g.events.get(id).map(|e| event_matches(e, specs)).unwrap_or(false));
                    if retry.is_none() {
                        return EVENT_LOOP_TIMED_OUT;
                    }
                }
            }
            None => {
                g = cv.wait(g).unwrap_or_else(|e| e.into_inner());
            }
        }
    }
}

static NEXT_HOTKEY_ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);

unsafe extern "C" fn register_event_hot_key(
    _key_code: u32,
    _modifiers: u32,
    _hot_key_id: u64,
    _target: *mut c_void,
    _options: u32,
    out_ref: *mut *mut c_void,
) -> i32 {
    let id = NEXT_HOTKEY_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if !out_ref.is_null() {
        unsafe { *out_ref = id as *mut c_void };
    }
    0
}

unsafe extern "C" fn unregister_event_hot_key(_hot_key_ref: *mut c_void) -> i32 {
    0
}

unsafe extern "C" fn get_current_event_button_state() -> u32 {
    let cls = objc::class_by_name("NSEvent");
    if cls == 0 {
        return 0;
    }
    unsafe { objc::msg_send(cls, "pressedMouseButtons", &[]) as u32 }
}

unsafe extern "C" fn get_current_key_modifiers() -> u32 {
    let cls = objc::class_by_name("NSEvent");
    if cls == 0 {
        return 0;
    }
    let flags = unsafe { objc::msg_send(cls, "modifierFlags", &[]) };
    let mut m = 0u32;
    if flags & (1 << 20) != 0 { m |= 1 << 8; }  // cmdKey
    if flags & (1 << 17) != 0 { m |= 1 << 9; }  // shiftKey
    if flags & (1 << 16) != 0 { m |= 1 << 10; } // alphaLock
    if flags & (1 << 19) != 0 { m |= 1 << 11; } // optionKey
    if flags & (1 << 18) != 0 { m |= 1 << 12; } // controlKey
    m
}

unsafe extern "C" fn enable_secure_event_input() -> i32 {
    SECURE_INPUT_COUNT.fetch_add(1, Ordering::AcqRel);
    OS_NO_ERR
}
unsafe extern "C" fn disable_secure_event_input() -> i32 {
    let mut cur = SECURE_INPUT_COUNT.load(Ordering::Acquire);
    while cur > 0 {
        match SECURE_INPUT_COUNT.compare_exchange_weak(cur, cur - 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => break,
            Err(actual) => cur = actual,
        }
    }
    OS_NO_ERR
}
unsafe extern "C" fn is_secure_event_input_enabled() -> u8 {
    u8::from(SECURE_INPUT_COUNT.load(Ordering::Acquire) > 0)
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ProcessSerialNumber {
    high: u32,
    low: u32,
}

#[repr(C)]
struct ProcessInfoRec {
    process_info_length: u32,
    _pad0: u32,
    process_name: *mut u8,
    process_number: ProcessSerialNumber,
    process_type: u32,
    process_signature: u32,
    process_mode: u32,
    _pad1: u32,
    process_location: usize,
    process_size: u32,
    process_free_mem: u32,
    process_launcher: ProcessSerialNumber,
    process_launch_date: u32,
    process_active_time: u32,
    process_app_ref: *mut u8,
}

fn resolve_psn_pid(psn: ProcessSerialNumber) -> Option<u32> {
    if psn.high != 0 {
        return None;
    }
    match psn.low {
        0 => None,
        2 => Some(std::process::id()), // kCurrentProcess
        pid => Path::new(&format!("/proc/{pid}")).exists().then_some(pid),
    }
}

unsafe extern "C" fn get_current_process(out_psn: *mut ProcessSerialNumber) -> i32 {
    if out_psn.is_null() {
        return OS_PARAM_ERR;
    }
    unsafe {
        *out_psn = ProcessSerialNumber {
            high: 0,
            low: std::process::id(),
        };
    }
    OS_NO_ERR
}

unsafe extern "C" fn get_process_pid(psn: *const ProcessSerialNumber, out_pid: *mut i32) -> i32 {
    if psn.is_null() || out_pid.is_null() {
        return OS_PARAM_ERR;
    }
    let Some(pid) = resolve_psn_pid(unsafe { *psn }) else { return PROC_NOT_FOUND };
    unsafe { *out_pid = pid as i32 };
    OS_NO_ERR
}

unsafe extern "C" fn same_process(a: *const ProcessSerialNumber, b: *const ProcessSerialNumber, out_same: *mut u8) -> i32 {
    if a.is_null() || b.is_null() || out_same.is_null() {
        return OS_PARAM_ERR;
    }
    let pa = resolve_psn_pid(unsafe { *a });
    let pb = resolve_psn_pid(unsafe { *b });
    unsafe { *out_same = u8::from(pa.is_some() && pa == pb) };
    OS_NO_ERR
}

unsafe extern "C" fn get_process_information(psn: *const ProcessSerialNumber, info: *mut ProcessInfoRec) -> i32 {
    if psn.is_null() || info.is_null() {
        return OS_PARAM_ERR;
    }
    let Some(pid) = resolve_psn_pid(unsafe { *psn }) else { return PROC_NOT_FOUND };
    let len = unsafe { (*info).process_info_length } as usize;
    if len < 32 {
        return OS_PARAM_ERR;
    }
    let comm = std::fs::read_to_string(format!("/proc/{pid}/comm"))
        .unwrap_or_else(|_| "obuntu-mac".into())
        .trim()
        .to_string();
    unsafe {
        let name_buf = (*info).process_name;
        if !name_buf.is_null() {
            // Pascal Str255 / Str63: length byte followed by characters.
            let bytes = comm.as_bytes();
            let n = bytes.len().min(63);
            *name_buf = n as u8;
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), name_buf.add(1), n);
        }
        (*info).process_number = ProcessSerialNumber { high: 0, low: pid };
        (*info).process_type = u32::from_be_bytes(*b"APPL");
        (*info).process_signature = u32::from_be_bytes(*b"????");
        (*info).process_mode = 0;
    }
    OS_NO_ERR
}

unsafe extern "C" fn transform_process_type(psn: *const ProcessSerialNumber, transform_state: u32) -> i32 {
    if psn.is_null() {
        return OS_PARAM_ERR;
    }
    let Some(pid) = resolve_psn_pid(unsafe { *psn }) else { return PROC_NOT_FOUND };
    if pid != std::process::id() {
        return OS_PARAM_ERR;
    }
    // 1 = ForegroundApplication -> Regular (0), 2 = BackgroundApplication -> Prohibited (2),
    // 4 = UIElementApplication -> Accessory (1)
    let policy: u64 = match transform_state {
        1 => 0,
        2 => 2,
        4 => 1,
        _ => return OS_PARAM_ERR,
    };
    // Never initialize AppKit / NSApp in a daemon or sandboxed helper process;
    // only update the activation policy if NSApplication already exists.
    let app = crate::frameworks::appkit::current_app();
    if app != 0 {
        unsafe { objc::msg_send(app, "setActivationPolicy:", &[policy]) };
    }
    OS_NO_ERR
}

unsafe extern "C" fn set_application_is_daemon(is_daemon: u8) -> i32 {
    let app = crate::frameworks::appkit::current_app();
    if app != 0 {
        let policy = if is_daemon != 0 { 2u64 } else { 0u64 };
        unsafe { objc::msg_send(app, "setActivationPolicy:", &[policy]) };
    }
    OS_NO_ERR
}

// ------------------------------------------------------------------ exported constants & symbol resolution

fn const_f64_cell(cell: &'static AtomicU64, v: f64) -> u64 {
    if cell.load(Ordering::Acquire) == 0 {
        let p = Box::leak(Box::new(v)) as *mut f64 as u64;
        let _ = cell.compare_exchange(0, p, Ordering::AcqRel, Ordering::Acquire);
    }
    cell.load(Ordering::Acquire)
}

fn constant_for(n: &str) -> Option<u64> {
    match n {
        "kCLLocationAccuracyBestForNavigation" => {
            static C: AtomicU64 = AtomicU64::new(0);
            return Some(const_f64_cell(&C, -2.0));
        }
        "kCLLocationAccuracyBest" => {
            static C: AtomicU64 = AtomicU64::new(0);
            return Some(const_f64_cell(&C, -1.0));
        }
        "kCLLocationAccuracyNearestTenMeters" => {
            static C: AtomicU64 = AtomicU64::new(0);
            return Some(const_f64_cell(&C, 10.0));
        }
        "kCLLocationAccuracyHundredMeters" => {
            static C: AtomicU64 = AtomicU64::new(0);
            return Some(const_f64_cell(&C, 100.0));
        }
        "kCLLocationAccuracyKilometer" => {
            static C: AtomicU64 = AtomicU64::new(0);
            return Some(const_f64_cell(&C, 1000.0));
        }
        "kCLLocationAccuracyThreeKilometers" => {
            static C: AtomicU64 = AtomicU64::new(0);
            return Some(const_f64_cell(&C, 3000.0));
        }
        _ => {}
    }

    let s = match n {
        // SystemConfiguration
        "kSCPropNetProxiesHTTPEnable" => "HTTPEnable",
        "kSCPropNetProxiesHTTPProxy" => "HTTPProxy",
        "kSCPropNetProxiesHTTPPort" => "HTTPPort",
        "kSCPropNetProxiesHTTPSEnable" => "HTTPSEnable",
        "kSCPropNetProxiesHTTPSProxy" => "HTTPSProxy",
        "kSCPropNetProxiesHTTPSPort" => "HTTPSPort",
        "kSCPropNetProxiesFTPEnable" => "FTPEnable",
        "kSCPropNetProxiesFTPProxy" => "FTPProxy",
        "kSCPropNetProxiesFTPPort" => "FTPPort",
        "kSCPropNetProxiesSOCKSEnable" => "SOCKSEnable",
        "kSCPropNetProxiesSOCKSProxy" => "SOCKSProxy",
        "kSCPropNetProxiesSOCKSPort" => "SOCKSPort",
        "kSCPropNetProxiesGopherEnable" => "GopherEnable",
        "kSCPropNetProxiesGopherProxy" => "GopherProxy",
        "kSCPropNetProxiesGopherPort" => "GopherPort",
        "kSCPropNetProxiesProxyAutoConfigEnable" => "ProxyAutoConfigEnable",
        "kSCPropNetProxiesProxyAutoConfigURLString" => "ProxyAutoConfigURLString",
        "kSCPropNetProxiesProxyAutoDiscoveryEnable" => "ProxyAutoDiscoveryEnable",
        "kSCPropNetProxiesExceptionsList" => "ExceptionsList",
        "kSCPropNetProxiesExcludeSimpleHostnames" => "ExcludeSimpleHostnames",
        "kSCEntNetInterface" => "Interface",
        "kSCEntNetIPv4" => "IPv4",
        "kSCEntNetIPv6" => "IPv6",
        "kSCEntNetDNS" => "DNS",
        "kSCEntNetProxies" => "Proxies",
        "kSCDynamicStorePropNetPrimaryInterface" => "PrimaryInterface",
        "kSCDynamicStorePropNetPrimaryService" => "PrimaryService",
        "kSCDynamicStoreDomainState" => "State",
        "kSCDynamicStoreDomainSetup" => "Setup",
        "kSCNetworkInterfaceTypeEthernet" => "Ethernet",
        "kSCNetworkInterfaceTypeIEEE80211" => "IEEE80211",
        "kSCNetworkInterfaceTypePPP" => "PPP",
        "kSCNetworkInterfaceTypeIPv4" => "IPv4",
        // OpenDirectory
        "kODRecordTypeUsers" => "dsRecTypeStandard:Users",
        "kODRecordTypeGroups" => "dsRecTypeStandard:Groups",
        "kODAttributeTypeUniqueID" => "dsAttrTypeStandard:UniqueID",
        "kODAttributeTypeStandardOnly" => "dsAttrTypeStandard:StandardOnly",
        "kODAttributeTypeRecordName" => "dsAttrTypeStandard:RecordName",
        "kODAttributeTypeMetaRecordName" => "dsAttrTypeStandard:MetaRecordName",
        "kODAttributeTypeAltSecurityIdentities" => "dsAttrTypeStandard:AltSecurityIdentities",
        "kODAttributeTypeAllAttributes" => "dsAttrTypeStandard:AllAttributes",
        // DiskArbitration
        "kDADiskDescriptionWatchVolumePath" | "kDADiskDescriptionVolumePathKey" => "DAVolumePath",
        "kDADiskDescriptionVolumeKindKey" => "DAVolumeKind",
        "kDADiskDescriptionMediaSizeKey" => "DAMediaSize",
        "kDADiskDescriptionMediaRemovableKey" => "DAMediaRemovable",
        "kDADiskDescriptionMediaWritableKey" => "DAMediaWritable",
        "kDADiskDescriptionMediaWholeKey" => "DAMediaWhole",
        "kDADiskDescriptionMediaBSDNameKey" => "DAMediaBSDName",
        "kDADiskDescriptionDeviceVendorKey" => "DADeviceVendor",
        "kDADiskDescriptionDeviceRevisionKey" => "DADeviceRevision",
        "kDADiskDescriptionDeviceModelKey" => "DADeviceModel",
        // Launch Services, Spotlight, ServiceManagement
        "kLSQuarantineTypeKey" => "LSQuarantineTypeKey",
        "kLSQuarantineOriginURLKey" => "LSQuarantineOriginURLKey",
        "kLSQuarantineDataURLKey" => "LSQuarantineDataURLKey",
        "kLSQuarantineAgentNameKey" => "LSQuarantineAgentNameKey",
        "kLSQuarantineAgentBundleIdentifierKey" => "LSQuarantineAgentBundleIdentifierKey",
        "kLSQuarantineTimeStampKey" => "LSQuarantineTimeStampKey",
        "kLSQuarantineTypeWebDownload" => "LSQuarantineTypeWebDownload",
        "kLSQuarantineTypeOtherDownload" => "LSQuarantineTypeOtherDownload",
        "kLSSharedFileListSessionLoginItems" => "com.apple.LSSharedFileList.SessionLoginItems",
        "kLSSharedFileListGlobalLoginItems" => "com.apple.LSSharedFileList.GlobalLoginItems",
        "kLSSharedFileListFavoriteItems" => "com.apple.LSSharedFileList.FavoriteItems",
        "kLSSharedFileListFavoriteVolumes" => "com.apple.LSSharedFileList.FavoriteVolumes",
        "kLSSharedFileListRecentApplicationItems" => "com.apple.LSSharedFileList.RecentApplicationItems",
        "kLSSharedFileListRecentDocumentItems" => "com.apple.LSSharedFileList.RecentDocumentItems",
        "kLSSharedFileListLoginItemHidden" => "com.apple.loginitem.HideOnLaunch",
        "kLSSharedFileListItemLast" => "com.apple.LSSharedFileList.ItemLast",
        "kLSSharedFileListItemBeforeFirst" => "com.apple.LSSharedFileList.ItemBeforeFirst",
        "_kLSOpenOptionBackgroundLaunchKey" => "LSOpenOptionBackgroundLaunchKey",
        "kMDItemWhereFroms" => "kMDItemWhereFroms",
        "kMDItemPath" => "kMDItemPath",
        "kMDItemFSName" => "kMDItemFSName",
        "kMDItemDisplayName" => "kMDItemDisplayName",
        "kMDItemFSSize" => "kMDItemFSSize",
        "kMDItemFSContentChangeDate" => "kMDItemFSContentChangeDate",
        "kMDItemContentModificationDate" => "kMDItemContentModificationDate",
        "kMDItemLastUsedDate" => "kMDItemLastUsedDate",
        "kMDItemFSCreationDate" => "kMDItemFSCreationDate",
        "kMDItemContentType" => "kMDItemContentType",
        "NSMetadataItemDisplayNameKey" => "kMDItemDisplayName",
        "NSMetadataItemPathKey" => "kMDItemPath",
        "NSMetadataQueryDidFinishGatheringNotification" => "NSMetadataQueryDidFinishGatheringNotification",
        "NSMetadataQueryUserHomeScope" => "NSMetadataQueryUserHomeScope",
        "kUTTypeGIF" => "com.compuserve.gif",
        "kSMDomainSystemLaunchd" => "kSMDomainSystemLaunchd",
        "kSMDomainUserLaunchd" => "kSMDomainUserLaunchd",
        "LAErrorDomain" => "com.apple.LocalAuthentication",
        "DCErrorDomain" => "com.apple.devicecheck.error",
        "WKErrorDomain" => "WKErrorDomain",
        "MTKTextureLoaderOptionSRGB" => "MTKTextureLoaderOptionSRGB",
        "NLTagSchemeTokenType" => "TokenType",
        "MKLaunchOptionsDirectionsModeKey" => "MKLaunchOptionsDirectionsMode",
        "MKLaunchOptionsDirectionsModeDefault" => "MKLaunchOptionsDirectionsModeDefault",
        "PHImageCancelledKey" => "PHImageCancelledKey",
        "PHImageErrorKey" => "PHImageErrorKey",
        "PHImageResultIsDegradedKey" => "PHImageResultIsDegradedKey",
        "PHLivePhotoInfoCancelledKey" => "PHLivePhotoInfoCancelledKey",
        "PHLivePhotoInfoErrorKey" => "PHLivePhotoInfoErrorKey",
        "PHLivePhotoInfoIsDegradedKey" => "PHLivePhotoInfoIsDegradedKey",
        // AuthenticationServices, UserNotifications, UTType tag classes, MediaAccessibility
        "ASWebAuthenticationSessionErrorDomain" => "com.apple.AuthenticationServices.WebAuthenticationSession",
        "ASAuthorizationErrorDomain" => "com.apple.AuthenticationServices.AuthorizationError",
        "ASAuthorizationScopeFullName" => "fullName",
        "ASAuthorizationScopeEmail" => "email",
        "ASAuthorizationPublicKeyCredentialUserVerificationPreferenceRequired" => "required",
        "ASAuthorizationPublicKeyCredentialUserVerificationPreferencePreferred" => "preferred",
        "ASAuthorizationPublicKeyCredentialUserVerificationPreferenceDiscouraged" => "discouraged",
        "ASAuthorizationPublicKeyCredentialAttestationKindNone" => "none",
        "UNErrorDomain" => "UNErrorDomain",
        "UNNotificationAttachmentOptionsTypeHintKey" => "UNNotificationAttachmentOptionsTypeHintKey",
        "UTTagClassMIMEType" => "public.mime-type",
        "UTTagClassFilenameExtension" => "public.filename-extension",
        "kMACaptionAppearanceSettingsChangedNotification" => "kMACaptionAppearanceSettingsChangedNotification",
        "MLModelCreatorDefinedKey" => "MLModelCreatorDefinedKey",
        "NSProcessPerformanceProfileDefault" => "NSProcessPerformanceProfileDefault",
        "NSProcessPerformanceProfileSustained" => "NSProcessPerformanceProfileSustained",
        "NSDeviceCertificationiPhonePerformanceGaming" => "NSDeviceCertificationiPhonePerformanceGaming",
        _ => return None,
    };
    Some(constant_str(s))
}

extern "C" fn cg_event_source_counter(_state_id: i32, _event_type: u32) -> u32 { 0 }
unsafe extern "C" fn copy_symbolic_hot_keys(out: *mut CFTypeRef) -> i32 {
    if !out.is_null() {
        *out = bridge::arr_new(&[], false);
    }
    0
}
unsafe extern "C" fn colorsync_profile_create(data: CFTypeRef, _err: *mut CFTypeRef) -> CFTypeRef {
    if data.is_null() { std::ptr::null() } else { cf::retain(data) }
}
unsafe extern "C" fn colorsync_profile_copy_desc(_profile: CFTypeRef) -> CFTypeRef {
    bridge::str_new("sRGB IEC61966-2.1", false)
}

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    if let Some(c) = constant_for(n) {
        return Some(c);
    }
    let f = |p: *const ()| Some(p as u64);
    match n {
        // BZip2
        "BZ2_bzDecompressInit" => f(bz_decompress_init as *const ()),
        "BZ2_bzDecompress" => f(bz_decompress as *const ()),
        "BZ2_bzDecompressEnd" => f(bz_decompress_end as *const ()),
        "BZ2_bzCompressInit" => f(bz_compress_init as *const ()),
        "BZ2_bzCompress" => f(bz_compress as *const ()),
        "BZ2_bzCompressEnd" => f(bz_compress_end as *const ()),
        "BZ2_bzBuffToBuffCompress" => f(bz_buff_compress as *const ()),
        "BZ2_bzBuffToBuffDecompress" => f(bz_buff_decompress as *const ()),

        // DNS Resolver
        "res_9_init" | "res_init" => f(res_9_init as *const ()),
        "res_9_ninit" | "res_ninit" => f(res_9_ninit as *const ()),
        "res_9_ndestroy" | "res_9_nclose" | "res_nclose" => f(res_9_ndestroy as *const ()),
        "res_9_getservers" => f(res_9_getservers as *const ()),
        "res_9_query" | "res_query" => f(res_9_query as *const ()),
        "res_9_nquery" | "res_nquery" => f(res_9_nquery as *const ()),
        "res_9_search" | "res_search" => f(res_9_search as *const ()),
        "res_9_nsearch" | "res_nsearch" => f(res_9_nsearch as *const ()),
        "res_9_dn_expand" | "dn_expand" => f(res_9_dn_expand as *const ()),

        // SystemConfiguration
        "SCError" => f(sc_error as *const ()),
        "SCErrorString" => f(sc_error_string as *const ()),
        "SCNetworkInterfaceGetTypeID" => f(sc_iface_get_type_id as *const ()),
        "SCNetworkServiceGetTypeID" => f(sc_iface_get_type_id as *const ()),
        "CGEventSourceCounterForEventType" => f(cg_event_source_counter as *const ()),
        "CopySymbolicHotKeys" => f(copy_symbolic_hot_keys as *const ()),
        "ColorSyncProfileCreate" => f(colorsync_profile_create as *const ()),
        "ColorSyncProfileCopyDescriptionString" => f(colorsync_profile_copy_desc as *const ()),
        "SCNetworkInterfaceCopyAll" => f(sc_network_interface_copy_all as *const ()),
        "SCNetworkInterfaceGetBSDName" => f(sc_network_interface_get_bsd_name as *const ()),
        "SCNetworkInterfaceGetHardwareAddressString" => f(sc_network_interface_get_hw_addr as *const ()),
        "SCNetworkInterfaceGetInterfaceType" => f(sc_network_interface_get_type as *const ()),
        "SCNetworkInterfaceGetLocalizedDisplayName" => f(sc_network_interface_get_display_name as *const ()),
        "SCPreferencesCreate" => f(sc_preferences_create as *const ()),
        "SCNetworkServiceCopyAll" => f(sc_network_service_copy_all as *const ()),
        "SCNetworkServiceGetInterface" => f(sc_network_service_get_interface as *const ()),
        "SCNetworkServiceGetServiceID" => f(sc_network_service_get_service_id as *const ()),
        "SCNetworkConnectionCreateWithServiceID" => f(sc_network_connection_create_with_service_id as *const ()),
        "SCNetworkConnectionGetStatus" => f(sc_network_connection_get_status as *const ()),
        "SCDynamicStoreKeyCreateProxies" => f(sc_key_create_proxies as *const ()),
        "SCDynamicStoreKeyCreateNetworkGlobalEntity" => f(sc_key_create_net_global as *const ()),
        "SCDynamicStoreKeyCreateNetworkInterfaceEntity" => f(sc_key_create_net_iface as *const ()),
        "SCDynamicStoreCopyLocalHostName" => f(sc_copy_local_host_name as *const ()),
        "SCDynamicStoreCopyConsoleUser" => f(sc_copy_console_user as *const ()),

        // DiskArbitration extras
        "DADiskCreateFromVolumePath" => f(da_disk_create_from_volume_path as *const ()),
        "DADiskGetBSDName" => f(da_disk_get_bsd_name as *const ()),
        "DADiskCopyWholeDisk" => f(da_disk_copy_whole_disk as *const ()),
        "DADiskCopyIOMedia" => f(da_disk_copy_io_media as *const ()),
        "DADiskClaim" => f(da_disk_claim as *const ()),
        "DADiskUnclaim" => f(da_disk_unclaim as *const ()),
        "DADiskUnmount" | "DADiskEject" => f(da_disk_unmount_or_eject as *const ()),
        "DARegisterDiskDescriptionChangedCallback" => f(da_register_cb_5 as *const ()),
        "DARegisterDiskDisappearedCallback" | "DARegisterDiskAppearedCallback" => f(da_register_cb_4 as *const ()),
        "DAUnregisterCallback" => f(da_unregister_cb as *const ()),
        "DADissenterCreate" => f(da_dissenter_create as *const ()),
        "DADissenterGetStatus" => f(da_dissenter_get_status as *const ()),
        "DADissenterGetStatusString" => f(da_dissenter_get_status_string as *const ()),
        "SMJobBless" => f(sm_job_bless as *const ()),

        // Carbon Pasteboard
        "PasteboardGetTypeID" => f(pb_get_type_id as *const ()),
        "PasteboardCreate" => f(pasteboard_create as *const ()),
        "PasteboardSynchronize" => f(pasteboard_synchronize as *const ()),
        "PasteboardClear" => f(pasteboard_clear as *const ()),
        "PasteboardGetItemCount" => f(pasteboard_get_item_count as *const ()),
        "PasteboardGetItemIdentifier" => f(pasteboard_get_item_identifier as *const ()),
        "PasteboardCopyItemFlavors" => f(pasteboard_copy_item_flavors as *const ()),
        "PasteboardCopyItemFlavorData" => f(pasteboard_copy_item_flavor_data as *const ()),
        "PasteboardPutItemFlavor" => f(pasteboard_put_item_flavor as *const ()),

        // Spotlight MDItem
        "MDItemGetTypeID" => f(md_get_type_id as *const ()),
        "MDItemCreate" => f(md_item_create as *const ()),
        "MDItemCreateWithURL" => f(md_item_create_with_url as *const ()),
        "MDItemCopyAttribute" => f(md_item_copy_attribute as *const ()),
        "MDItemCopyAttributes" => f(md_item_copy_attributes as *const ()),
        "MDItemCopyAttributeNames" => f(md_item_copy_attribute_names as *const ()),
        "MDItemSetAttribute" => f(md_item_set_attribute as *const ()),

        // Launch Services & Shared File Lists
        "LSCopyDefaultRoleHandlerForContentType" => f(ls_copy_default_role_handler as *const ()),
        "LSCopyDefaultHandlerForURLScheme" => f(ls_copy_default_handler_for_scheme as *const ()),
        "LSRegisterURL" => f(ls_register_url as *const ()),
        "LSSharedFileListGetTypeID" => f(sfl_get_type_id as *const ()),
        "LSSharedFileListItemGetTypeID" => f(sfi_get_type_id as *const ()),
        "LSSharedFileListCreate" => f(ls_shared_list_create as *const ()),
        "LSSharedFileListGetSeedValue" => f(ls_shared_list_get_seed as *const ()),
        "LSSharedFileListCopySnapshot" => f(ls_shared_list_copy_snapshot as *const ()),
        "LSSharedFileListInsertItemURL" => f(ls_shared_list_insert_url as *const ()),
        "LSSharedFileListItemRemove" => f(ls_shared_list_item_remove as *const ()),
        "LSSharedFileListItemCopyResolvedURL" => f(ls_shared_list_item_copy_resolved_url as *const ()),
        "LSSharedFileListItemResolve" => f(ls_shared_list_item_resolve as *const ()),
        "LSSharedFileListItemCopyDisplayName" => f(ls_shared_list_item_copy_display_name as *const ()),
        "LSSharedFileListItemGetID" => f(ls_shared_list_item_get_id as *const ()),
        "LSSharedFileListItemCopyProperty" => f(ls_shared_list_item_copy_property as *const ()),

        // MediaAccessibility
        "MACaptionAppearanceGetForegroundOpacity" => f(ma_get_fg_opacity as *const ()),
        "MACaptionAppearanceGetBackgroundOpacity" => f(ma_get_bg_opacity as *const ()),
        "MACaptionAppearanceGetWindowOpacity" => f(ma_get_win_opacity as *const ()),
        "MACaptionAppearanceGetWindowRoundedCornerRadius" => f(ma_get_corner_radius as *const ()),
        "MACaptionAppearanceGetRelativeCharacterSize" => f(ma_get_rel_char_size as *const ()),
        "MACaptionAppearanceGetTextEdgeStyle" => f(ma_get_text_edge_style as *const ()),
        "MACaptionAppearanceCopyForegroundColor" => f(ma_copy_fg_color as *const ()),
        "MACaptionAppearanceCopyBackgroundColor" => f(ma_copy_bg_color as *const ()),
        "MACaptionAppearanceCopyWindowColor" => f(ma_copy_win_color as *const ()),
        "MACaptionAppearanceCopyFontDescriptorForStyle" => f(ma_copy_font_desc as *const ()),

        // Carbon Event Manager & Process Manager
        "GetApplicationEventTarget" => f(get_application_event_target as *const ()),
        "GetEventDispatcherTarget" => f(get_event_dispatcher_target as *const ()),
        "GetMainEventQueue" => f(get_main_event_queue as *const ()),
        "GetCurrentEventQueue" => f(get_current_event_queue as *const ()),
        "GetCurrentEventTime" => f(get_current_event_time as *const ()),
        "CreateEvent" => f(create_event as *const ()),
        "RetainEvent" => f(retain_event as *const ()),
        "ReleaseEvent" => f(release_event as *const ()),
        "GetEventClass" => f(get_event_class as *const ()),
        "GetEventKind" => f(get_event_kind as *const ()),
        "GetEventTime" => f(get_event_time as *const ()),
        "SetEventParameter" => f(set_event_parameter as *const ()),
        "GetEventParameter" => f(get_event_parameter as *const ()),
        "InstallEventHandler" => f(install_event_handler as *const ()),
        "RemoveEventHandler" => f(remove_event_handler as *const ()),
        "AddEventTypesToHandler" => f(add_event_types_to_handler as *const ()),
        "RemoveEventTypesFromHandler" => f(remove_event_types_from_handler as *const ()),
        "SendEventToEventTarget" => f(send_event_to_event_target as *const ()),
        "CallNextEventHandler" => f(call_next_event_handler as *const ()),
        "PostEventToQueue" => f(post_event_to_queue as *const ()),
        "ReceiveNextEvent" => f(receive_next_event as *const ()),
        "GetCurrentKeyModifiers" | "GetCurrentEventKeyModifiers" => f(get_current_key_modifiers as *const ()),
        "GetCurrentEventButtonState" => f(get_current_event_button_state as *const ()),
        "RegisterEventHotKey" => f(register_event_hot_key as *const ()),
        "UnregisterEventHotKey" => f(unregister_event_hot_key as *const ()),
        "EnableSecureEventInput" => f(enable_secure_event_input as *const ()),
        "DisableSecureEventInput" => f(disable_secure_event_input as *const ()),
        "IsSecureEventInputEnabled" => f(is_secure_event_input_enabled as *const ()),
        "GetCurrentProcess" => f(get_current_process as *const ()),
        "GetProcessPID" => f(get_process_pid as *const ()),
        "SameProcess" => f(same_process as *const ()),
        "GetProcessInformation" => f(get_process_information as *const ()),
        "TransformProcessType" => f(transform_process_type as *const ()),
        "SetApplicationIsDaemon" => f(set_application_is_daemon as *const ()),
        // Universal Access Zoom
        "UAZoomEnabled" => f(ua_zoom_enabled as *const ()),
        "UAZoomChangeFocus" => f(ua_zoom_change_focus as *const ()),
        _ => None,
    }
}

unsafe extern "C" fn ua_zoom_enabled() -> u8 {
    if std::env::var_os("OBUNTU_MAC_OFFSCREEN").is_some() {
        return 0;
    }
    if let Ok(out) = std::process::Command::new("hyprctl").args(["getoption", "cursor:zoom_factor"]).output() {
        if let Ok(s) = std::str::from_utf8(&out.stdout) {
            for line in s.lines() {
                if let Some(rest) = line.trim().strip_prefix("float:") {
                    if let Ok(v) = rest.trim().parse::<f64>() {
                        return u8::from(v > 1.01);
                    }
                }
            }
        }
    }
    0
}
unsafe extern "C" fn ua_zoom_change_focus(_in_rect: *const std::ffi::c_void, _highlight_rect: *const std::ffi::c_void, _change_type: u32) -> i32 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(C)]
    struct BzStream {
        next_in: *const u8,
        avail_in: c_uint,
        total_in_lo32: c_uint,
        total_in_hi32: c_uint,
        next_out: *mut u8,
        avail_out: c_uint,
        total_out_lo32: c_uint,
        total_out_hi32: c_uint,
        state: *mut c_void,
        bzalloc: *mut c_void,
        bzfree: *mut c_void,
        opaque: *mut c_void,
    }

    #[test]
    fn bzip2_compresses_and_decompresses_real_streams() {
        if Bz2Lib::get().is_none() {
            eprintln!("SKIP bzip2: libbz2.so.1.0 not present");
            return;
        }
        assert_eq!(unsafe { bz_decompress_init(std::ptr::null_mut(), 0, 0) }, BZ_PARAM_ERROR);
        let mut plain = b"Obuntu macOS native layer BZip2 streaming round-trip! ".repeat(24);
        let mut comp = vec![0u8; plain.len() + 600];
        let mut comp_len = comp.len() as c_uint;
        let rc = unsafe { bz_buff_compress(comp.as_mut_ptr(), &mut comp_len, plain.as_mut_ptr(), plain.len() as c_uint, 1, 0, 0) };
        assert_eq!(rc, 0);
        comp.truncate(comp_len as usize);
        assert!(comp.len() < plain.len());

        // Stream-decompress via BZ2_bzDecompressInit / BZ2_bzDecompress / BZ2_bzDecompressEnd
        let mut out = vec![0u8; plain.len()];
        let mut strm = BzStream {
            next_in: comp.as_ptr(),
            avail_in: comp.len() as c_uint,
            total_in_lo32: 0,
            total_in_hi32: 0,
            next_out: out.as_mut_ptr(),
            avail_out: out.len() as c_uint,
            total_out_lo32: 0,
            total_out_hi32: 0,
            state: std::ptr::null_mut(),
            bzalloc: std::ptr::null_mut(),
            bzfree: std::ptr::null_mut(),
            opaque: std::ptr::null_mut(),
        };
        assert_eq!(unsafe { bz_decompress_init(&mut strm as *mut _ as *mut c_void, 0, 0) }, 0);
        let drc = unsafe { bz_decompress(&mut strm as *mut _ as *mut c_void) };
        assert_eq!(drc, 4); // BZ_STREAM_END
        assert_eq!(unsafe { bz_decompress_end(&mut strm as *mut _ as *mut c_void) }, 0);
        assert_eq!(out, plain);
    }

    #[test]
    fn resolv_parses_ipv4_ipv6_and_reads_system_nameservers() {
        let parsed = parse_resolv_conf("search local\nnameserver 1.1.1.1 # cf\nnameserver 2606:4700:4700::1111\n");
        assert_eq!(
            parsed,
            vec![
                DnsServer::V4(Ipv4Addr::new(1, 1, 1, 1), 53),
                DnsServer::V6("2606:4700:4700::1111".parse().unwrap(), 0, 53),
            ]
        );
        let mut u4 = [0u8; RES_UNION_SIZE];
        parsed[0].write_bsd_union(&mut u4);
        assert_eq!(u4[0], 16);
        assert_eq!(u4[1], MAC_AF_INET);
        assert_eq!(u16::from_be_bytes([u4[2], u4[3]]), 53);
        assert_eq!(&u4[4..8], &[1, 1, 1, 1]);

        let mut u6 = [0u8; RES_UNION_SIZE];
        parsed[1].write_bsd_union(&mut u6);
        assert_eq!(u6[0], 28);
        assert_eq!(u6[1], MAC_AF_INET6);

        if Path::new("/etc/resolv.conf").exists() {
            let mut state = [0u64; 80];
            let sp = state.as_mut_ptr() as *mut u8;
            assert_eq!(unsafe { res_9_ninit(sp) }, 0);
            let mut addrs = [[0u8; RES_UNION_SIZE]; 8];
            let n = unsafe { res_9_getservers(sp, addrs.as_mut_ptr(), 8) };
            assert!(n >= 1, "expected at least one DNS server from /etc/resolv.conf");
            assert!(addrs[0][1] == MAC_AF_INET || addrs[0][1] == MAC_AF_INET6);
            unsafe { res_9_ndestroy(sp) };
        }
    }

    #[test]
    fn system_configuration_disk_arbitration_and_media_accessibility_report_live_data() {
        // SystemConfiguration
        let host = unsafe { sc_copy_local_host_name(std::ptr::null()) };
        assert!(!cfx::text(host).unwrap_or_default().is_empty());
        cf::release(host);

        let mut uid = u32::MAX;
        let mut gid = u32::MAX;
        let user = unsafe { sc_copy_console_user(std::ptr::null(), &mut uid, &mut gid) };
        assert!(!cfx::text(user).unwrap_or_default().is_empty());
        assert_ne!(uid, u32::MAX);
        cf::release(user);

        let ifaces = unsafe { sc_network_interface_copy_all() };
        assert!(!ifaces.is_null());
        for it in bridge::arr_values(ifaces) {
            let bsd = unsafe { sc_network_interface_get_bsd_name(it) };
            let ty = unsafe { sc_network_interface_get_type(it) };
            assert!(!cfx::text(bsd).unwrap_or_default().is_empty());
            assert!(!cfx::text(ty).unwrap_or_default().is_empty());
        }
        cf::release(ifaces);

        // DiskArbitration on `/` (if backed by a `/dev/*` block device)
        let root_s = cfx::s("/");
        let root_url = bridge::url_from_path(root_s, true);
        cf::release(root_s);
        if bsd_for_volume_path("/").is_some() {
            let disk = unsafe { da_disk_create_from_volume_path(std::ptr::null(), std::ptr::null(), root_url) };
            assert!(!disk.is_null());
            let bsd_ptr = unsafe { da_disk_get_bsd_name(disk) };
            assert!(!bsd_ptr.is_null());
            let desc = crate::frameworks::services::da_disk_copy_desc(disk);
            let sz = bridge::num_as_i64(cfx::dict_get_str(desc, "DAMediaSize")).unwrap_or(0);
            assert!(sz > 0, "expected non-zero root disk size, got {sz}");
            let whole = unsafe { da_disk_copy_whole_disk(disk) };
            assert!(!whole.is_null());
            cf::release(whole);
            cf::release(desc);
            cf::release(disk);
        }
        cf::release(root_url);

        // MediaAccessibility
        let mut beh = 0i64;
        assert_eq!(unsafe { ma_get_fg_opacity(0, &mut beh) }, 1.0);
        assert_eq!(beh, MA_BEHAVIOR_USE_VALUE);
        assert_eq!(unsafe { ma_get_bg_opacity(0, &mut beh) }, 0.75);
        let fg = unsafe { ma_copy_fg_color(0, &mut beh) };
        let fd = unsafe { ma_copy_font_desc(0, &mut beh, 0) };
        assert!(!fg.is_null());
        assert!(!fd.is_null());
        cf::release(fg);
        cf::release(fd);
    }

    #[test]
    fn spotlight_mditem_xattrs_pasteboard_shared_file_list_and_carbon_events_work() {
        let dir = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into());
        let file_path = Path::new(&dir).join(format!("obuntu-mditem-{}.txt", std::process::id()));
        std::fs::write(&file_path, b"hello spotlight xattr").expect("write temp file");

        // MDItem + xattr round-trip
        let p_cf = cfx::s(&file_path.to_string_lossy());
        let md = unsafe { md_item_create(std::ptr::null(), p_cf) };
        cf::release(p_cf);
        assert!(!md.is_null());
        let k_size = cfx::s("kMDItemFSSize");
        let sz_cf = unsafe { md_item_copy_attribute(md, k_size) };
        cf::release(k_size);
        assert_eq!(bridge::num_as_i64(sz_cf), Some(21));
        cf::release(sz_cf);

        let k_where = cfx::s("kMDItemWhereFroms");
        let urls = cfx::arr(vec![cfx::s("https://example.org/file.txt"), cfx::s("https://example.org/")]);
        let set_ok = unsafe { md_item_set_attribute(md, k_where, urls) };
        cf::release(urls);
        if set_ok != 0 {
            assert_eq!(
                xattr_get(&file_path, "user.xdg.origin.url").as_deref(),
                Some(&b"https://example.org/file.txt"[..])
            );
            let got = unsafe { md_item_copy_attribute(md, k_where) };
            let vals = bridge::arr_values(got);
            assert_eq!(vals.len(), 2);
            assert_eq!(cfx::text(vals[0]).as_deref(), Some("https://example.org/file.txt"));
            cf::release(got);
        }
        cf::release(k_where);
        cf::release(md);

        // Isolated LSSharedFileList in TMPDIR (never touches ~/.config)
        let cfg_dir = Path::new(&dir).join(format!("obuntu-xdg-cfg-{}", std::process::id()));
        std::env::set_var("OBUNTU_MAC_XDG_CONFIG_DIR", &cfg_dir);
        let kind = cfx::s("com.apple.LSSharedFileList.SessionLoginItems");
        let sfl = unsafe { ls_shared_list_create(std::ptr::null(), kind, std::ptr::null()) };
        cf::release(kind);
        let u_s = cfx::s(&file_path.to_string_lossy());
        let u_cf = bridge::url_from_path(u_s, false);
        cf::release(u_s);
        let disp = cfx::s("TestHelper");
        let item = unsafe { ls_shared_list_insert_url(sfl, std::ptr::null(), disp, std::ptr::null(), u_cf, std::ptr::null(), std::ptr::null()) };
        cf::release(disp);
        cf::release(u_cf);
        assert!(!item.is_null());
        let mut seed = 0u32;
        let snap = unsafe { ls_shared_list_copy_snapshot(sfl, &mut seed) };
        assert_eq!(bridge::arr_values(snap).len(), 1);
        cf::release(snap);
        assert_eq!(unsafe { ls_shared_list_item_remove(sfl, item) }, OS_NO_ERR);
        cf::release(item);
        cf::release(sfl);
        std::env::remove_var("OBUNTU_MAC_XDG_CONFIG_DIR");
        let _ = std::fs::remove_dir_all(&cfg_dir);
        let _ = std::fs::remove_file(&file_path);

        // Carbon Pasteboard over a private named pasteboard (never alters user clipboard)
        let pb_name = cfx::s("com.obuntu.test.pasteboard");
        let mut pb: CFTypeRef = std::ptr::null();
        assert_eq!(unsafe { pasteboard_create(pb_name, &mut pb) }, OS_NO_ERR);
        cf::release(pb_name);
        assert_eq!(unsafe { pasteboard_clear(pb) }, OS_NO_ERR);
        let flavor = cfx::s("public.utf8-plain-text");
        let payload = cfx::data(b"carbon-clipboard-ok");
        assert_eq!(unsafe { pasteboard_put_item_flavor(pb, 1, flavor, payload, 0) }, OS_NO_ERR);
        cf::release(payload);
        let mut count = 0usize;
        assert_eq!(unsafe { pasteboard_get_item_count(pb, &mut count) }, OS_NO_ERR);
        assert_eq!(count, 1);
        let mut id = 0usize;
        assert_eq!(unsafe { pasteboard_get_item_identifier(pb, 1, &mut id) }, OS_NO_ERR);
        let mut out_d: CFTypeRef = std::ptr::null();
        assert_eq!(unsafe { pasteboard_copy_item_flavor_data(pb, id, flavor, &mut out_d) }, OS_NO_ERR);
        assert_eq!(bridge::data_bytes(out_d).as_deref(), Some(&b"carbon-clipboard-ok"[..]));
        cf::release(out_d);
        cf::release(flavor);
        cf::release(pb);

        // Carbon Event Manager: chained CallNextEventHandler + parameter round-trip + queue timeout
        unsafe extern "C" fn inner_handler(_call: usize, ev: usize, ud: usize) -> i32 {
            let mut val = 0u32;
            let rc = unsafe { get_event_parameter(ev, 0x7072_6d31, 0x7569_3332, std::ptr::null_mut(), 4, std::ptr::null_mut(), &mut val as *mut u32 as *mut u8) };
            if rc == OS_NO_ERR {
                unsafe { *(ud as *mut u32) += val };
                OS_NO_ERR
            } else {
                rc
            }
        }
        unsafe extern "C" fn outer_handler(call: usize, ev: usize, ud: usize) -> i32 {
            unsafe { *(ud as *mut u32) += 100 };
            unsafe { call_next_event_handler(call, ev) }
        }
        let spec = EventTypeSpec { event_class: 0x5445_5354, event_kind: 7 };
        let mut acc = 0u32;
        let mut h1 = 0usize;
        let mut h2 = 0usize;
        assert_eq!(unsafe { install_event_handler(TARGET_APPLICATION, inner_handler as usize, 1, &spec, &mut acc as *mut u32 as usize, &mut h1) }, OS_NO_ERR);
        assert_eq!(unsafe { install_event_handler(TARGET_APPLICATION, outer_handler as usize, 1, &spec, &mut acc as *mut u32 as usize, &mut h2) }, OS_NO_ERR);

        let mut ev = 0usize;
        assert_eq!(unsafe { create_event(std::ptr::null(), 0x5445_5354, 7, 0.0, 0, &mut ev) }, OS_NO_ERR);
        let pval = 42u32;
        assert_eq!(unsafe { set_event_parameter(ev, 0x7072_6d31, 0x7569_3332, 4, &pval as *const u32 as *const u8) }, OS_NO_ERR);
        assert_eq!(unsafe { send_event_to_event_target(ev, TARGET_APPLICATION) }, OS_NO_ERR);
        assert_eq!(acc, 142);

        let mut recv_ev = 0usize;
        assert_eq!(unsafe { receive_next_event(1, &spec, 0.0, 1, &mut recv_ev) }, EVENT_LOOP_TIMED_OUT);
        assert_eq!(unsafe { post_event_to_queue(QUEUE_MAIN, ev, 1) }, OS_NO_ERR);
        assert_eq!(unsafe { receive_next_event(1, &spec, 0.05, 1, &mut recv_ev) }, OS_NO_ERR);
        assert_eq!(recv_ev, ev);
        unsafe { release_event(recv_ev) };
        unsafe { release_event(ev) };
        unsafe { remove_event_handler(h2) };
        unsafe { remove_event_handler(h1) };

        // Process Manager
        let mut psn = ProcessSerialNumber { high: 0, low: 0 };
        assert_eq!(unsafe { get_current_process(&mut psn) }, OS_NO_ERR);
        let mut pid = 0i32;
        assert_eq!(unsafe { get_process_pid(&psn, &mut pid) }, OS_NO_ERR);
        assert_eq!(pid as u32, std::process::id());
        let mut name_p = [0u8; 64];
        let mut rec = unsafe { std::mem::zeroed::<ProcessInfoRec>() };
        rec.process_info_length = std::mem::size_of::<ProcessInfoRec>() as u32;
        rec.process_name = name_p.as_mut_ptr();
        assert_eq!(unsafe { get_process_information(&psn, &mut rec) }, OS_NO_ERR);
        assert!(name_p[0] > 0);
        let bad = ProcessSerialNumber { high: 0, low: u32::MAX - 1 };
        assert_eq!(unsafe { get_process_information(&bad, &mut rec) }, PROC_NOT_FOUND);
    }

    #[test]
    fn constants_hold_expected_corelocation_and_sc_values() {
        let cell = resolve("_kSCPropNetProxiesHTTPEnable").expect("HTTPEnable") as *const u64;
        let s = unsafe { *cell } as CFTypeRef;
        assert_eq!(cf::string::to_string(s).as_deref(), Some("HTTPEnable"));
        let best = resolve("_kCLLocationAccuracyBest").expect("Best") as *const f64;
        assert_eq!(unsafe { *best }, -1.0);
        let hundred = resolve("_kCLLocationAccuracyHundredMeters").expect("Best") as *const f64;
        assert_eq!(unsafe { *hundred }, 100.0);
    }

    #[test]
    fn desktop_objc_classes_respond_to_expected_selectors() {
        super::super::ensure();
        let mm = super::super::objc_util::send(super::super::objc_util::cls("MXMetricManager"), "sharedManager", &[]);
        assert_ne!(mm, 0);
        let wifi = super::super::objc_util::send(super::super::objc_util::cls("CWWiFiClient"), "sharedWiFiClient", &[]);
        assert_ne!(wifi, 0);
        let focus = super::super::objc_util::send(super::super::objc_util::cls("INFocusStatusCenter"), "defaultCenter", &[]);
        assert_ne!(focus, 0);
        let sec = super::super::objc_util::send(super::super::objc_util::cls("NSUnitDuration"), "seconds", &[]);
        assert_ne!(sec, 0);
    }
}

pub fn register() {
    use super::objc_util::{self as ou, def_class};
    use std::sync::atomic::{AtomicU64, Ordering};

    // --- MetricKit: MXMetricManager, MXHistogramBucket ---
    static MX_SHARED: AtomicU64 = AtomicU64::new(0);
    static MX_SUBS: OnceLock<Mutex<Vec<u64>>> = OnceLock::new();
    extern "C" fn mx_shared(_cls: u64, _sel: u64) -> u64 {
        let cur = MX_SHARED.load(Ordering::Acquire);
        if cur != 0 {
            return cur;
        }
        let inst = ou::alloc_init("MXMetricManager");
        let _ = MX_SHARED.compare_exchange(0, inst, Ordering::AcqRel, Ordering::Acquire);
        MX_SHARED.load(Ordering::Acquire)
    }
    extern "C" fn mx_add_sub(_self: u64, _sel: u64, sub: u64) {
        if sub != 0 {
            let mut g = MX_SUBS.get_or_init(|| Mutex::new(Vec::new())).lock().unwrap_or_else(|e| e.into_inner());
            if !g.contains(&sub) {
                g.push(sub);
            }
        }
    }
    extern "C" fn mx_remove_sub(_self: u64, _sel: u64, sub: u64) {
        if let Some(m) = MX_SUBS.get() {
            m.lock().unwrap_or_else(|e| e.into_inner()).retain(|&x| x != sub);
        }
    }
    extern "C" fn mx_empty_array(_self: u64, _sel: u64) -> u64 {
        ou::autorelease(bridge::arr_new(&[], false) as u64)
    }
    extern "C" fn mx_make_log(_cls: u64, _sel: u64, _cat: u64) -> u64 {
        0
    }
    def_class(
        "MXMetricManager",
        "NSObject",
        &[
            ("sharedManager", mx_shared as *const (), "@@:", true),
            ("makeLogHandleWithCategory:", mx_make_log as *const (), "@@:@", true),
            ("addSubscriber:", mx_add_sub as *const (), "v@:@", false),
            ("removeSubscriber:", mx_remove_sub as *const (), "v@:@", false),
            ("pastPayloads", mx_empty_array as *const (), "@@:", false),
            ("pastDiagnosticPayloads", mx_empty_array as *const (), "@@:", false),
        ],
    );
    extern "C" fn ret_zero(_self: u64, _sel: u64) -> u64 { 0 }
    def_class(
        "MXHistogramBucket",
        "NSObject",
        &[
            ("bucketStart", ret_zero as *const (), "@@:", false),
            ("bucketEnd", ret_zero as *const (), "@@:", false),
            ("bucketCount", ret_zero as *const (), "Q@:", false),
        ],
    );

    // --- CoreWLAN: CWWiFiClient, CWInterface (backed by /sys/class/net/*/wireless) ---
    static WIFI_SHARED: AtomicU64 = AtomicU64::new(0);
    static WIFI_DELEGATE: AtomicU64 = AtomicU64::new(0);
    static IFACE_NAMES: OnceLock<Mutex<HashMap<u64, String>>> = OnceLock::new();
    fn linux_wifi_ifaces() -> Vec<String> {
        let mut out = Vec::new();
        if let Ok(rd) = std::fs::read_dir("/sys/class/net") {
            for ent in rd.flatten() {
                if ent.path().join("wireless").exists() {
                    out.push(ent.file_name().to_string_lossy().into_owned());
                }
            }
        }
        out.sort();
        out
    }
    fn make_cw_interface(name: String) -> u64 {
        let inst = ou::new_inst("CWInterface");
        IFACE_NAMES.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner()).insert(inst, name);
        inst
    }
    extern "C" fn cw_shared(_cls: u64, _sel: u64) -> u64 {
        let cur = WIFI_SHARED.load(Ordering::Acquire);
        if cur != 0 { return cur; }
        let inst = ou::alloc_init("CWWiFiClient");
        let _ = WIFI_SHARED.compare_exchange(0, inst, Ordering::AcqRel, Ordering::Acquire);
        WIFI_SHARED.load(Ordering::Acquire)
    }
    extern "C" fn cw_iface(_self: u64, _sel: u64) -> u64 {
        linux_wifi_ifaces().into_iter().next().map(make_cw_interface).unwrap_or(0)
    }
    extern "C" fn cw_iface_named(_self: u64, _sel: u64, name: u64) -> u64 {
        let req = ou::text(name);
        if req.is_empty() {
            return cw_iface(_self, _sel);
        }
        if linux_wifi_ifaces().iter().any(|x| x == &req) {
            make_cw_interface(req)
        } else {
            0
        }
    }
    extern "C" fn cw_ifaces(_self: u64, _sel: u64) -> u64 {
        let items: Vec<CFTypeRef> = linux_wifi_ifaces().into_iter().map(|n| make_cw_interface(n) as CFTypeRef).collect();
        ou::autorelease(bridge::arr_new(&items, false) as u64)
    }
    extern "C" fn cw_iface_names(_self: u64, _sel: u64) -> u64 {
        let items: Vec<CFTypeRef> = linux_wifi_ifaces().into_iter().map(|n| bridge::str_new(&n, false)).collect();
        let arr = bridge::arr_new(&items, false) as u64;
        for p in items { cf::release(p); }
        ou::autorelease(arr)
    }
    extern "C" fn cw_delegate(_self: u64, _sel: u64) -> u64 { WIFI_DELEGATE.load(Ordering::Acquire) }
    extern "C" fn cw_set_delegate(_self: u64, _sel: u64, d: u64) { WIFI_DELEGATE.store(d, Ordering::Release); }
    extern "C" fn cw_ok_bool(_self: u64, _sel: u64, _arg: u64, _err: u64) -> u8 { 1 }
    extern "C" fn cw_ok_bool1(_self: u64, _sel: u64, _err: u64) -> u8 { 1 }
    extern "C" fn cwi_name(self_: u64, _sel: u64) -> u64 {
        let n = IFACE_NAMES.get().and_then(|m| m.lock().unwrap_or_else(|e| e.into_inner()).get(&self_).cloned()).unwrap_or_default();
        ou::ns(&n)
    }
    extern "C" fn cwi_power(self_: u64, _sel: u64) -> u8 {
        let n = IFACE_NAMES.get().and_then(|m| m.lock().unwrap_or_else(|e| e.into_inner()).get(&self_).cloned()).unwrap_or_default();
        let up = std::fs::read_to_string(format!("/sys/class/net/{n}/operstate")).map(|s| s.trim() == "up").unwrap_or(false);
        u8::from(up)
    }
    extern "C" fn cwi_zero_f64(_self: u64, _sel: u64) -> f64 { 0.0 }
    def_class(
        "CWWiFiClient",
        "NSObject",
        &[
            ("sharedWiFiClient", cw_shared as *const (), "@@:", true),
            ("interfaceNames", cw_iface_names as *const (), "@@:", true),
            ("interface", cw_iface as *const (), "@@:", false),
            ("interfaceWithName:", cw_iface_named as *const (), "@@:@", false),
            ("interfaces", cw_ifaces as *const (), "@@:", false),
            ("delegate", cw_delegate as *const (), "@@:", false),
            ("setDelegate:", cw_set_delegate as *const (), "v@:@", false),
            ("startMonitoringEventWithType:error:", cw_ok_bool as *const (), "B@:q^@", false),
            ("stopMonitoringEventWithType:error:", cw_ok_bool as *const (), "B@:q^@", false),
            ("stopMonitoringAllEventsAndReturnError:", cw_ok_bool1 as *const (), "B@:^@", false),
        ],
    );
    def_class(
        "CWInterface",
        "NSObject",
        &[
            ("interfaceName", cwi_name as *const (), "@@:", false),
            ("powerOn", cwi_power as *const (), "B@:", false),
            ("ssid", ret_zero as *const (), "@@:", false),
            ("bssid", ret_zero as *const (), "@@:", false),
            ("rssiValue", ret_zero as *const (), "q@:", false),
            ("noiseMeasurement", ret_zero as *const (), "q@:", false),
            ("transmitRate", cwi_zero_f64 as *const (), "d@:", false),
        ],
    );

    // --- Intents: INFocusStatusCenter, INFocusStatus ---
    static FOCUS_SHARED: AtomicU64 = AtomicU64::new(0);
    extern "C" fn focus_default(_cls: u64, _sel: u64) -> u64 {
        let cur = FOCUS_SHARED.load(Ordering::Acquire);
        if cur != 0 { return cur; }
        let inst = ou::alloc_init("INFocusStatusCenter");
        let _ = FOCUS_SHARED.compare_exchange(0, inst, Ordering::AcqRel, Ordering::Acquire);
        FOCUS_SHARED.load(Ordering::Acquire)
    }
    extern "C" fn focus_auth_status(_self: u64, _sel: u64) -> i64 { 2 } // Denied/not granted by default
    extern "C" fn focus_req_auth(_self: u64, _sel: u64, blk: *mut u8) {
        if !blk.is_null() {
            let inv = crate::frameworks::blocks::invoke_ptr(blk);
            if inv != 0 {
                let f: extern "C" fn(*mut u8, i64) = unsafe { std::mem::transmute(inv) };
                f(blk, 2);
            }
        }
    }
    extern "C" fn focus_status(_self: u64, _sel: u64) -> u64 { ou::new_inst("INFocusStatus") }
    def_class(
        "INFocusStatus",
        "NSObject",
        &[("isFocused", ret_zero as *const (), "@@:", false)],
    );
    def_class(
        "INFocusStatusCenter",
        "NSObject",
        &[
            ("defaultCenter", focus_default as *const (), "@@:", true),
            ("authorizationStatus", focus_auth_status as *const (), "q@:", false),
            ("requestAuthorizationWithCompletionHandler:", focus_req_auth as *const (), "v@:@?", false),
            ("focusStatus", focus_status as *const (), "@@:", false),
        ],
    );

    // --- Foundation units: NSUnitDuration, NSUnitInformationStorage ---
    static UNIT_SYMS: OnceLock<Mutex<HashMap<u64, &'static str>>> = OnceLock::new();
    fn make_unit(cls_name: &str, sym: &'static str) -> u64 {
        let inst = ou::new_inst(cls_name);
        UNIT_SYMS.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|e| e.into_inner()).insert(inst, sym);
        inst
    }
    extern "C" fn unit_symbol(self_: u64, _sel: u64) -> u64 {
        let s = UNIT_SYMS.get().and_then(|m| m.lock().unwrap_or_else(|e| e.into_inner()).get(&self_).copied()).unwrap_or("");
        ou::ns(s)
    }
    extern "C" fn ud_sec(_c: u64, _s: u64) -> u64 { make_unit("NSUnitDuration", "s") }
    extern "C" fn ud_ms(_c: u64, _s: u64) -> u64 { make_unit("NSUnitDuration", "ms") }
    extern "C" fn ud_us(_c: u64, _s: u64) -> u64 { make_unit("NSUnitDuration", "µs") }
    extern "C" fn ud_ns(_c: u64, _s: u64) -> u64 { make_unit("NSUnitDuration", "ns") }
    extern "C" fn ud_min(_c: u64, _s: u64) -> u64 { make_unit("NSUnitDuration", "min") }
    extern "C" fn ud_hr(_c: u64, _s: u64) -> u64 { make_unit("NSUnitDuration", "hr") }
    def_class(
        "NSUnitDuration",
        "NSObject",
        &[
            ("seconds", ud_sec as *const (), "@@:", true),
            ("milliseconds", ud_ms as *const (), "@@:", true),
            ("microseconds", ud_us as *const (), "@@:", true),
            ("nanoseconds", ud_ns as *const (), "@@:", true),
            ("minutes", ud_min as *const (), "@@:", true),
            ("hours", ud_hr as *const (), "@@:", true),
            ("baseUnit", ud_sec as *const (), "@@:", true),
            ("symbol", unit_symbol as *const (), "@@:", false),
        ],
    );
    extern "C" fn ui_b(_c: u64, _s: u64) -> u64 { make_unit("NSUnitInformationStorage", "B") }
    extern "C" fn ui_kb(_c: u64, _s: u64) -> u64 { make_unit("NSUnitInformationStorage", "kB") }
    extern "C" fn ui_mb(_c: u64, _s: u64) -> u64 { make_unit("NSUnitInformationStorage", "MB") }
    extern "C" fn ui_gb(_c: u64, _s: u64) -> u64 { make_unit("NSUnitInformationStorage", "GB") }
    extern "C" fn ui_kib(_c: u64, _s: u64) -> u64 { make_unit("NSUnitInformationStorage", "KiB") }
    extern "C" fn ui_mib(_c: u64, _s: u64) -> u64 { make_unit("NSUnitInformationStorage", "MiB") }
    extern "C" fn ui_gib(_c: u64, _s: u64) -> u64 { make_unit("NSUnitInformationStorage", "GiB") }
    def_class(
        "NSUnitInformationStorage",
        "NSObject",
        &[
            ("bytes", ui_b as *const (), "@@:", true),
            ("kilobytes", ui_kb as *const (), "@@:", true),
            ("megabytes", ui_mb as *const (), "@@:", true),
            ("gigabytes", ui_gb as *const (), "@@:", true),
            ("kibibytes", ui_kib as *const (), "@@:", true),
            ("mebibytes", ui_mib as *const (), "@@:", true),
            ("gibibytes", ui_gib as *const (), "@@:", true),
            ("baseUnit", ui_b as *const (), "@@:", true),
            ("symbol", unit_symbol as *const (), "@@:", false),
        ],
    );

    // --- AppKit: NSWritingToolsCoordinator (macOS 15+) ---
    extern "C" fn wt_init_del(self_: u64, _sel: u64, _del: u64) -> u64 { self_ }
    def_class(
        "NSWritingToolsCoordinator",
        "NSObject",
        &[
            ("initWithDelegate:", wt_init_del as *const (), "@@:@", false),
            ("isWritingToolsAvailable", ret_zero as *const (), "B@:", true),
        ],
    );
}
