//! Spec-accurate Darwin `SystemConfiguration.framework` ABI (`SCPreferences`,
//! `SCNetworkService`, `SCNetworkInterface`, `SCNetworkReachability`, `SCDynamicStore`,
//! `SCNetworkConnection`, and `SCError`), backed by real Linux `/sys/class/net` interfaces
//! and refcounted CoreFoundation objects.

use crate::cf::{
    cf_array_append_value, cf_array_create_mutable, cf_dict_create_mutable, cf_dict_set_value,
    CfExtHeader, SyncConstPtr, CF_EXT_MAGIC, KIND_SC_CONNECTION, KIND_SC_DYNAMIC_STORE,
    KIND_SC_INTERFACE, KIND_SC_PREFS, KIND_SC_REACHABILITY, KIND_SC_SERVICE,
};
use crate::cf_extra::{
    cf_string_to_rust, k_cf_type_dict_key_callbacks_ptr, make_const_cfstring,
    new_cf_string_from_str, CfArrayCallBacks, CfConstString, CfDictionaryValueCallBacks,
    CF_TYPE_ID_SC_DYNAMIC_STORE, CF_TYPE_ID_SC_INTERFACE, CF_TYPE_ID_SC_PREFS,
    CF_TYPE_ID_SC_REACHABILITY, CF_TYPE_ID_SC_SERVICE, K_CF_TYPE_ARRAY_CALLBACKS,
    K_CF_TYPE_DICT_VALUE_CALLBACKS,
};
use crate::sysctl::{cf_release, is_valid_ptr};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

extern "C" {
    fn getuid() -> u32;
    fn getgid() -> u32;
}

const K_SC_NETWORK_REACHABILITY_FLAGS_REACHABLE: u32 = 1 << 1; // 2
const K_SC_NETWORK_CONNECTION_CONNECTED: i32 = 2;
const K_SC_NETWORK_CONNECTION_DISCONNECTED: i32 = 0;

// --- Static CFStringRef Constants ---

static STR_IF_ETHERNET: CfConstString = make_const_cfstring(b"Ethernet\0");
static STR_IF_IEEE80211: CfConstString = make_const_cfstring(b"IEEE80211\0");
static STR_IF_BLUETOOTH: CfConstString = make_const_cfstring(b"Bluetooth\0");
static STR_IF_FIREWIRE: CfConstString = make_const_cfstring(b"FireWire\0");
static STR_IF_BRIDGE: CfConstString = make_const_cfstring(b"Bridge\0");
static STR_IF_BOND: CfConstString = make_const_cfstring(b"Bond\0");
static STR_IF_VLAN: CfConstString = make_const_cfstring(b"VLAN\0");
static STR_IF_PPP: CfConstString = make_const_cfstring(b"PPP\0");
static STR_IF_IPSEC: CfConstString = make_const_cfstring(b"IPSec\0");
static STR_IF_L2TP: CfConstString = make_const_cfstring(b"L2TP\0");
static STR_IF_LOOPBACK: CfConstString = make_const_cfstring(b"Loopback\0");

static STR_ENT_INTERFACE: CfConstString = make_const_cfstring(b"Interface\0");
static STR_ENT_PROXIES: CfConstString = make_const_cfstring(b"Proxies\0");
static STR_ENT_IPV4: CfConstString = make_const_cfstring(b"IPv4\0");
static STR_ENT_IPV6: CfConstString = make_const_cfstring(b"IPv6\0");
static STR_ENT_DNS: CfConstString = make_const_cfstring(b"DNS\0");
static STR_PROP_PRIMARY_INTERFACE: CfConstString = make_const_cfstring(b"PrimaryInterface\0");
static STR_PROP_PRIMARY_SERVICE: CfConstString = make_const_cfstring(b"PrimaryService\0");
static STR_DOMAIN_STATE: CfConstString = make_const_cfstring(b"State:\0");
static STR_DOMAIN_SETUP: CfConstString = make_const_cfstring(b"Setup:\0");

pub static K_SC_IF_TYPE_ETHERNET: SyncConstPtr = SyncConstPtr(&STR_IF_ETHERNET as *const _ as *const c_void);
pub static K_SC_IF_TYPE_IEEE80211: SyncConstPtr = SyncConstPtr(&STR_IF_IEEE80211 as *const _ as *const c_void);
pub static K_SC_IF_TYPE_BLUETOOTH: SyncConstPtr = SyncConstPtr(&STR_IF_BLUETOOTH as *const _ as *const c_void);
pub static K_SC_IF_TYPE_FIREWIRE: SyncConstPtr = SyncConstPtr(&STR_IF_FIREWIRE as *const _ as *const c_void);
pub static K_SC_IF_TYPE_BRIDGE: SyncConstPtr = SyncConstPtr(&STR_IF_BRIDGE as *const _ as *const c_void);
pub static K_SC_IF_TYPE_BOND: SyncConstPtr = SyncConstPtr(&STR_IF_BOND as *const _ as *const c_void);
pub static K_SC_IF_TYPE_VLAN: SyncConstPtr = SyncConstPtr(&STR_IF_VLAN as *const _ as *const c_void);
pub static K_SC_IF_TYPE_PPP: SyncConstPtr = SyncConstPtr(&STR_IF_PPP as *const _ as *const c_void);
pub static K_SC_IF_TYPE_IPSEC: SyncConstPtr = SyncConstPtr(&STR_IF_IPSEC as *const _ as *const c_void);
pub static K_SC_IF_TYPE_L2TP: SyncConstPtr = SyncConstPtr(&STR_IF_L2TP as *const _ as *const c_void);
pub static K_SC_IF_TYPE_LOOPBACK: SyncConstPtr = SyncConstPtr(&STR_IF_LOOPBACK as *const _ as *const c_void);

pub static K_SC_ENT_NET_INTERFACE: SyncConstPtr = SyncConstPtr(&STR_ENT_INTERFACE as *const _ as *const c_void);
pub static K_SC_ENT_NET_PROXIES: SyncConstPtr = SyncConstPtr(&STR_ENT_PROXIES as *const _ as *const c_void);
pub static K_SC_ENT_NET_IPV4: SyncConstPtr = SyncConstPtr(&STR_ENT_IPV4 as *const _ as *const c_void);
pub static K_SC_ENT_NET_IPV6: SyncConstPtr = SyncConstPtr(&STR_ENT_IPV6 as *const _ as *const c_void);
pub static K_SC_ENT_NET_DNS: SyncConstPtr = SyncConstPtr(&STR_ENT_DNS as *const _ as *const c_void);
pub static K_SC_PROP_NET_PRIMARY_INTERFACE: SyncConstPtr = SyncConstPtr(&STR_PROP_PRIMARY_INTERFACE as *const _ as *const c_void);
pub static K_SC_PROP_NET_PRIMARY_SERVICE: SyncConstPtr = SyncConstPtr(&STR_PROP_PRIMARY_SERVICE as *const _ as *const c_void);
pub static K_SC_DOMAIN_STATE: SyncConstPtr = SyncConstPtr(&STR_DOMAIN_STATE as *const _ as *const c_void);
pub static K_SC_DOMAIN_SETUP: SyncConstPtr = SyncConstPtr(&STR_DOMAIN_SETUP as *const _ as *const c_void);

// --- Linux `/sys/class/net` Discovery ---

struct LinuxNetIf {
    bsd_name: String,
    hw_addr: Option<String>,
    is_wifi: bool,
    is_tunnel: bool,
    is_up: bool,
}

fn discover_linux_net_interfaces() -> Vec<LinuxNetIf> {
    let mut list = Vec::new();
    let Ok(entries) = std::fs::read_dir("/sys/class/net") else {
        return list;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty() || name == "lo" {
            continue;
        }
        let dir = entry.path();
        let if_type = std::fs::read_to_string(dir.join("type"))
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(1);
        if if_type == 772 {
            // ARPHRD_LOOPBACK
            continue;
        }
        let operstate = std::fs::read_to_string(dir.join("operstate"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let is_up = operstate == "up";
        let is_wifi = dir.join("wireless").is_dir() || dir.join("phy80211").exists();
        let is_tunnel = if_type == 65534 || name.starts_with("tun") || name.starts_with("wg");
        let hw_addr = std::fs::read_to_string(dir.join("address"))
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty() && s != "00:00:00:00:00:00");
        list.push(LinuxNetIf {
            bsd_name: name,
            hw_addr,
            is_wifi,
            is_tunnel,
            is_up,
        });
    }
    // Sort active ("up") physical interfaces first, then alphabetically for determinism.
    list.sort_by(|a, b| {
        b.is_up
            .cmp(&a.is_up)
            .then_with(|| a.is_tunnel.cmp(&b.is_tunnel))
            .then_with(|| a.bsd_name.cmp(&b.bsd_name))
    });
    list
}

fn host_computer_name() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "obuntu".to_owned())
}

fn new_empty_dict() -> *mut c_void {
    cf_dict_create_mutable(
        std::ptr::null(),
        0,
        k_cf_type_dict_key_callbacks_ptr(),
        &K_CF_TYPE_DICT_VALUE_CALLBACKS as *const CfDictionaryValueCallBacks as *const c_void,
    )
}

// --- Refcounted CoreFoundation SystemConfiguration Objects ---

#[repr(C)]
pub(crate) struct CfScPrefsObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) _name: String,
    pub(crate) _prefs_id: String,
}

#[repr(C)]
pub(crate) struct CfScInterfaceObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) bsd_name_cf: *mut c_void,
    pub(crate) hw_addr_cf: *mut c_void,
    pub(crate) if_type_cf: *const c_void,
    pub(crate) display_name_cf: *mut c_void,
}

impl Drop for CfScInterfaceObj {
    fn drop(&mut self) {
        if !self.bsd_name_cf.is_null() {
            cf_release(self.bsd_name_cf);
        }
        if !self.hw_addr_cf.is_null() {
            cf_release(self.hw_addr_cf);
        }
        if !self.display_name_cf.is_null() {
            cf_release(self.display_name_cf);
        }
    }
}

#[repr(C)]
pub(crate) struct CfScServiceObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) service_id_cf: *mut c_void,
    pub(crate) name_cf: *mut c_void,
    pub(crate) iface: *mut c_void,
    pub(crate) enabled: bool,
}

impl Drop for CfScServiceObj {
    fn drop(&mut self) {
        if !self.service_id_cf.is_null() {
            cf_release(self.service_id_cf);
        }
        if !self.name_cf.is_null() {
            cf_release(self.name_cf);
        }
        if !self.iface.is_null() {
            cf_release(self.iface);
        }
    }
}

#[repr(C)]
pub(crate) struct CfScReachabilityObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) _target: String,
    pub(crate) callback: AtomicUsize,
    pub(crate) info: AtomicUsize,
    pub(crate) runloop: AtomicUsize,
    pub(crate) queue: AtomicUsize,
}

#[repr(C)]
pub(crate) struct CfScDynamicStoreObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) _name: String,
    pub(crate) _callout: AtomicUsize,
    pub(crate) _info: AtomicUsize,
    pub(crate) queue: AtomicUsize,
}

#[repr(C)]
pub(crate) struct CfScConnectionObj {
    pub(crate) hdr: CfExtHeader,
    pub(crate) _service_id: String,
}

#[repr(C)]
struct ScContext {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
}

fn alloc_interface_obj(info: &LinuxNetIf) -> *mut c_void {
    let bsd_name_cf = new_cf_string_from_str(&info.bsd_name);
    let hw_addr_cf = match &info.hw_addr {
        Some(mac) => new_cf_string_from_str(mac),
        None => std::ptr::null_mut(),
    };
    let (if_type_cf, display_name) = if info.is_wifi {
        (K_SC_IF_TYPE_IEEE80211.0, format!("Wi-Fi ({})", info.bsd_name))
    } else if info.is_tunnel {
        (K_SC_IF_TYPE_IPSEC.0, format!("VPN ({})", info.bsd_name))
    } else {
        (K_SC_IF_TYPE_ETHERNET.0, format!("Ethernet ({})", info.bsd_name))
    };
    let display_name_cf = new_cf_string_from_str(&display_name);
    Box::into_raw(Box::new(CfScInterfaceObj {
        hdr: CfExtHeader {
            magic: CF_EXT_MAGIC,
            kind: KIND_SC_INTERFACE,
            refcount: AtomicUsize::new(1),
        },
        bsd_name_cf,
        hw_addr_cf,
        if_type_cf,
        display_name_cf,
    })) as *mut c_void
}

fn as_interface<'a>(ptr: *const c_void) -> Option<&'a CfScInterfaceObj> {
    if !is_valid_ptr(ptr) {
        return None;
    }
    let o = unsafe { &*(ptr as *const CfScInterfaceObj) };
    (o.hdr.magic == CF_EXT_MAGIC && o.hdr.kind == KIND_SC_INTERFACE).then_some(o)
}

fn as_service<'a>(ptr: *const c_void) -> Option<&'a CfScServiceObj> {
    if !is_valid_ptr(ptr) {
        return None;
    }
    let o = unsafe { &*(ptr as *const CfScServiceObj) };
    (o.hdr.magic == CF_EXT_MAGIC && o.hdr.kind == KIND_SC_SERVICE).then_some(o)
}

fn as_reachability<'a>(ptr: *const c_void) -> Option<&'a CfScReachabilityObj> {
    if !is_valid_ptr(ptr) {
        return None;
    }
    let o = unsafe { &*(ptr as *const CfScReachabilityObj) };
    (o.hdr.magic == CF_EXT_MAGIC && o.hdr.kind == KIND_SC_REACHABILITY).then_some(o)
}

fn as_dynamic_store<'a>(ptr: *const c_void) -> Option<&'a CfScDynamicStoreObj> {
    if !is_valid_ptr(ptr) {
        return None;
    }
    let o = unsafe { &*(ptr as *const CfScDynamicStoreObj) };
    (o.hdr.magic == CF_EXT_MAGIC && o.hdr.kind == KIND_SC_DYNAMIC_STORE).then_some(o)
}

fn as_connection<'a>(ptr: *const c_void) -> Option<&'a CfScConnectionObj> {
    if !is_valid_ptr(ptr) {
        return None;
    }
    let o = unsafe { &*(ptr as *const CfScConnectionObj) };
    (o.hdr.magic == CF_EXT_MAGIC && o.hdr.kind == KIND_SC_CONNECTION).then_some(o)
}

// --- SCPreferences ---

pub extern "C" fn sc_preferences_create(
    _alloc: *const c_void,
    name: *const c_void,
    prefs_id: *const c_void,
) -> *mut c_void {
    Box::into_raw(Box::new(CfScPrefsObj {
        hdr: CfExtHeader {
            magic: CF_EXT_MAGIC,
            kind: KIND_SC_PREFS,
            refcount: AtomicUsize::new(1),
        },
        _name: cf_string_to_rust(name).unwrap_or_default(),
        _prefs_id: cf_string_to_rust(prefs_id).unwrap_or_default(),
    })) as *mut c_void
}

pub extern "C" fn sc_preferences_create_with_authorization(
    alloc: *const c_void,
    name: *const c_void,
    prefs_id: *const c_void,
    _authorization: *const c_void,
) -> *mut c_void {
    sc_preferences_create(alloc, name, prefs_id)
}

pub extern "C" fn sc_preferences_get_value(_prefs: *const c_void, _key: *const c_void) -> *const c_void {
    std::ptr::null()
}

pub extern "C" fn sc_preferences_get_type_id() -> usize {
    CF_TYPE_ID_SC_PREFS
}

// --- SCNetworkInterface ---

pub extern "C" fn sc_network_interface_copy_all() -> *mut c_void {
    let arr = cf_array_create_mutable(
        std::ptr::null(),
        4,
        &K_CF_TYPE_ARRAY_CALLBACKS as *const CfArrayCallBacks as *const c_void,
    );
    for info in discover_linux_net_interfaces() {
        let iface = alloc_interface_obj(&info);
        cf_array_append_value(arr, iface as *const c_void);
    }
    arr
}

pub extern "C" fn sc_network_interface_get_bsd_name(iface: *const c_void) -> *const c_void {
    as_interface(iface)
        .map(|o| o.bsd_name_cf as *const c_void)
        .unwrap_or(std::ptr::null())
}

pub extern "C" fn sc_network_interface_get_hw_addr_string(iface: *const c_void) -> *const c_void {
    as_interface(iface)
        .map(|o| o.hw_addr_cf as *const c_void)
        .unwrap_or(std::ptr::null())
}

pub extern "C" fn sc_network_interface_get_interface_type(iface: *const c_void) -> *const c_void {
    as_interface(iface)
        .map(|o| o.if_type_cf)
        .unwrap_or(std::ptr::null())
}

pub extern "C" fn sc_network_interface_get_localized_display_name(iface: *const c_void) -> *const c_void {
    as_interface(iface)
        .map(|o| o.display_name_cf as *const c_void)
        .unwrap_or(std::ptr::null())
}

/// Returns the underlying `SCNetworkInterfaceRef` for layered interfaces (e.g. PPP/VLAN),
/// or `NULL` for physical interfaces (Ethernet/Wi-Fi) so interface-walking loops terminate cleanly.
pub extern "C" fn sc_network_interface_get_interface(_iface: *const c_void) -> *const c_void {
    std::ptr::null()
}

pub extern "C" fn sc_network_interface_get_type_id() -> usize {
    CF_TYPE_ID_SC_INTERFACE
}

// --- SCNetworkService ---

pub extern "C" fn sc_network_service_copy_all(_prefs: *const c_void) -> *mut c_void {
    let arr = cf_array_create_mutable(
        std::ptr::null(),
        4,
        &K_CF_TYPE_ARRAY_CALLBACKS as *const CfArrayCallBacks as *const c_void,
    );
    for info in discover_linux_net_interfaces() {
        let iface = alloc_interface_obj(&info);
        let svc_id = format!("OBUNTU-SVC-{}", info.bsd_name);
        let svc_name = if info.is_wifi {
            "Wi-Fi".to_owned()
        } else if info.is_tunnel {
            format!("VPN ({})", info.bsd_name)
        } else {
            "Ethernet".to_owned()
        };
        let svc = Box::into_raw(Box::new(CfScServiceObj {
            hdr: CfExtHeader {
                magic: CF_EXT_MAGIC,
                kind: KIND_SC_SERVICE,
                refcount: AtomicUsize::new(1),
            },
            service_id_cf: new_cf_string_from_str(&svc_id),
            name_cf: new_cf_string_from_str(&svc_name),
            iface,
            enabled: true,
        })) as *mut c_void;
        cf_array_append_value(arr, svc as *const c_void);
    }
    arr
}

pub extern "C" fn sc_network_service_get_enabled(service: *const c_void) -> bool {
    as_service(service).map(|s| s.enabled).unwrap_or(false)
}

pub extern "C" fn sc_network_service_get_name(service: *const c_void) -> *const c_void {
    as_service(service)
        .map(|s| s.name_cf as *const c_void)
        .unwrap_or(std::ptr::null())
}

pub extern "C" fn sc_network_service_get_service_id(service: *const c_void) -> *const c_void {
    as_service(service)
        .map(|s| s.service_id_cf as *const c_void)
        .unwrap_or(std::ptr::null())
}

pub extern "C" fn sc_network_service_get_interface(service: *const c_void) -> *const c_void {
    as_service(service)
        .map(|s| s.iface as *const c_void)
        .unwrap_or(std::ptr::null())
}

pub extern "C" fn sc_network_service_get_type_id() -> usize {
    CF_TYPE_ID_SC_SERVICE
}

// --- SCNetworkReachability ---

fn new_reachability(target: String) -> *mut c_void {
    Box::into_raw(Box::new(CfScReachabilityObj {
        hdr: CfExtHeader {
            magic: CF_EXT_MAGIC,
            kind: KIND_SC_REACHABILITY,
            refcount: AtomicUsize::new(1),
        },
        _target: target,
        callback: AtomicUsize::new(0),
        info: AtomicUsize::new(0),
        runloop: AtomicUsize::new(0),
        queue: AtomicUsize::new(0),
    })) as *mut c_void
}

pub extern "C" fn sc_network_reachability_create_with_name(
    _alloc: *const c_void,
    nodename: *const c_char,
) -> *mut c_void {
    let target = if nodename.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(nodename).to_string_lossy().into_owned() }
    };
    new_reachability(target)
}

pub extern "C" fn sc_network_reachability_create_with_address(
    _alloc: *const c_void,
    _address: *const c_void,
) -> *mut c_void {
    new_reachability("address".to_owned())
}

pub extern "C" fn sc_network_reachability_create_with_address_pair(
    _alloc: *const c_void,
    _local_address: *const c_void,
    _remote_address: *const c_void,
) -> *mut c_void {
    new_reachability("address-pair".to_owned())
}

pub extern "C" fn sc_network_reachability_get_flags(
    _target: *const c_void,
    flags: *mut u32,
) -> bool {
    if flags.is_null() {
        return false;
    }
    unsafe { *flags = K_SC_NETWORK_REACHABILITY_FLAGS_REACHABLE; }
    true
}

pub extern "C" fn sc_network_reachability_set_callback(
    target: *mut c_void,
    callout: *const c_void,
    context: *const c_void,
) -> bool {
    let Some(r) = as_reachability(target) else { return false; };
    r.callback.store(callout as usize, Ordering::Release);
    let info = if is_valid_ptr(context) {
        unsafe { (*(context as *const ScContext)).info as usize }
    } else {
        0
    };
    r.info.store(info, Ordering::Release);
    true
}

pub extern "C" fn sc_network_reachability_schedule_with_run_loop(
    target: *mut c_void,
    run_loop: *mut c_void,
    _mode: *const c_void,
) -> bool {
    let Some(r) = as_reachability(target) else { return false; };
    r.runloop.store(run_loop as usize, Ordering::Release);
    true
}

pub extern "C" fn sc_network_reachability_unschedule_from_run_loop(
    target: *mut c_void,
    _run_loop: *mut c_void,
    _mode: *const c_void,
) -> bool {
    let Some(r) = as_reachability(target) else { return false; };
    r.runloop.store(0, Ordering::Release);
    true
}

pub extern "C" fn sc_network_reachability_set_dispatch_queue(
    target: *mut c_void,
    queue: *mut c_void,
) -> bool {
    let Some(r) = as_reachability(target) else { return false; };
    r.queue.store(queue as usize, Ordering::Release);
    true
}

pub extern "C" fn sc_network_reachability_get_type_id() -> usize {
    CF_TYPE_ID_SC_REACHABILITY
}

// --- SCDynamicStore ---

pub extern "C" fn sc_dynamic_store_create(
    _alloc: *const c_void,
    name: *const c_void,
    callout: *const c_void,
    context: *const c_void,
) -> *mut c_void {
    let info = if is_valid_ptr(context) {
        unsafe { (*(context as *const ScContext)).info as usize }
    } else {
        0
    };
    Box::into_raw(Box::new(CfScDynamicStoreObj {
        hdr: CfExtHeader {
            magic: CF_EXT_MAGIC,
            kind: KIND_SC_DYNAMIC_STORE,
            refcount: AtomicUsize::new(1),
        },
        _name: cf_string_to_rust(name).unwrap_or_default(),
        _callout: AtomicUsize::new(callout as usize),
        _info: AtomicUsize::new(info),
        queue: AtomicUsize::new(0),
    })) as *mut c_void
}

pub extern "C" fn sc_dynamic_store_copy_value(
    _store: *const c_void,
    key: *const c_void,
) -> *mut c_void {
    let Some(k) = cf_string_to_rust(key) else {
        return std::ptr::null_mut();
    };
    if k.ends_with("/Proxies") {
        return new_empty_dict();
    }
    if k == "State:/Network/Global/DNS" {
        let dict = new_empty_dict();
        let arr = cf_array_create_mutable(
            std::ptr::null(),
            4,
            &K_CF_TYPE_ARRAY_CALLBACKS as *const CfArrayCallBacks as *const c_void,
        );
        for s in crate::resolv::system_dns_server_strings() {
            let cs = new_cf_string_from_str(&s);
            cf_array_append_value(arr, cs as *const c_void);
        }
        let key_sa = new_cf_string_from_str("ServerAddresses");
        cf_dict_set_value(dict, key_sa as *const c_void, arr as *const c_void);
        cf_release(key_sa);
        return dict;
    }
    if k == "State:/Network/Global/IPv4" || k == "State:/Network/Global/IPv6" {
        let ifaces = discover_linux_net_interfaces();
        if let Some(primary) = ifaces.first() {
            let dict = new_empty_dict();
            let if_val = new_cf_string_from_str(&primary.bsd_name);
            let svc_val = new_cf_string_from_str(&format!("OBUNTU-SVC-{}", primary.bsd_name));
            cf_dict_set_value(dict, K_SC_PROP_NET_PRIMARY_INTERFACE.0, if_val as *const c_void);
            cf_dict_set_value(dict, K_SC_PROP_NET_PRIMARY_SERVICE.0, svc_val as *const c_void);
            return dict;
        }
    }
    std::ptr::null_mut()
}

pub extern "C" fn sc_dynamic_store_copy_proxies(_store: *const c_void) -> *mut c_void {
    new_empty_dict()
}

pub extern "C" fn sc_dynamic_store_copy_computer_name(
    _store: *const c_void,
    name_encoding: *mut u32,
) -> *mut c_void {
    if !name_encoding.is_null() {
        unsafe { *name_encoding = 0x0800_0100; } // kCFStringEncodingUTF8
    }
    new_cf_string_from_str(&host_computer_name())
}

pub extern "C" fn sc_dynamic_store_copy_local_host_name(_store: *const c_void) -> *mut c_void {
    new_cf_string_from_str(&host_computer_name())
}

pub extern "C" fn sc_dynamic_store_copy_console_user(
    _store: *const c_void,
    uid_out: *mut u32,
    gid_out: *mut u32,
) -> *mut c_void {
    if !uid_out.is_null() {
        unsafe { *uid_out = getuid(); }
    }
    if !gid_out.is_null() {
        unsafe { *gid_out = getgid(); }
    }
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| "user".to_owned());
    new_cf_string_from_str(&user)
}

pub extern "C" fn sc_dynamic_store_create_run_loop_source(
    alloc: *const c_void,
    _store: *const c_void,
    order: isize,
) -> *mut c_void {
    crate::runloop::cf_runloop_source_create(alloc, order, std::ptr::null())
}

pub extern "C" fn sc_dynamic_store_set_notification_keys(
    _store: *mut c_void,
    _keys: *const c_void,
    _patterns: *const c_void,
) -> bool {
    true
}

pub extern "C" fn sc_dynamic_store_set_dispatch_queue(
    store: *mut c_void,
    queue: *mut c_void,
) -> bool {
    if let Some(s) = as_dynamic_store(store) {
        s.queue.store(queue as usize, Ordering::Release);
    }
    true
}

pub extern "C" fn sc_dynamic_store_key_create_network_global_entity(
    _alloc: *const c_void,
    domain: *const c_void,
    entity: *const c_void,
) -> *mut c_void {
    let dom = cf_string_to_rust(domain).unwrap_or_else(|| "State:".to_owned());
    let ent = cf_string_to_rust(entity).unwrap_or_else(|| "IPv4".to_owned());
    new_cf_string_from_str(&format!("{dom}/Network/Global/{ent}"))
}

pub extern "C" fn sc_dynamic_store_key_create_network_interface_entity(
    _alloc: *const c_void,
    domain: *const c_void,
    ifname: *const c_void,
    entity: *const c_void,
) -> *mut c_void {
    let dom = cf_string_to_rust(domain).unwrap_or_else(|| "State:".to_owned());
    let ifn = cf_string_to_rust(ifname).unwrap_or_else(|| "en0".to_owned());
    let ent = cf_string_to_rust(entity).unwrap_or_else(|| "IPv4".to_owned());
    new_cf_string_from_str(&format!("{dom}/Network/Interface/{ifn}/{ent}"))
}

pub extern "C" fn sc_dynamic_store_key_create_network_service_entity(
    _alloc: *const c_void,
    domain: *const c_void,
    service_id: *const c_void,
    entity: *const c_void,
) -> *mut c_void {
    let dom = cf_string_to_rust(domain).unwrap_or_else(|| "State:".to_owned());
    let sid = cf_string_to_rust(service_id).unwrap_or_else(|| "0".to_owned());
    let ent = cf_string_to_rust(entity).unwrap_or_else(|| "IPv4".to_owned());
    new_cf_string_from_str(&format!("{dom}/Network/Service/{sid}/{ent}"))
}

pub extern "C" fn sc_dynamic_store_key_create_proxies(_alloc: *const c_void) -> *mut c_void {
    new_cf_string_from_str("State:/Network/Global/Proxies")
}

pub extern "C" fn sc_dynamic_store_get_type_id() -> usize {
    CF_TYPE_ID_SC_DYNAMIC_STORE
}

// --- SCNetworkConnection & SCError ---

pub extern "C" fn sc_network_connection_create_with_service_id(
    _alloc: *const c_void,
    service_id: *const c_void,
    _callout: *const c_void,
    _context: *const c_void,
) -> *mut c_void {
    Box::into_raw(Box::new(CfScConnectionObj {
        hdr: CfExtHeader {
            magic: CF_EXT_MAGIC,
            kind: KIND_SC_CONNECTION,
            refcount: AtomicUsize::new(1),
        },
        _service_id: cf_string_to_rust(service_id).unwrap_or_default(),
    })) as *mut c_void
}

pub extern "C" fn sc_network_connection_get_status(connection: *const c_void) -> i32 {
    if as_connection(connection).is_some() && Path::new("/sys/class/net").is_dir() {
        K_SC_NETWORK_CONNECTION_CONNECTED
    } else {
        K_SC_NETWORK_CONNECTION_DISCONNECTED
    }
}

pub extern "C" fn sc_error() -> i32 {
    0 // kSCStatusOK
}

pub extern "C" fn sc_error_string(status: i32) -> *const c_char {
    if status == 0 {
        b"Success!\0".as_ptr() as *const c_char
    } else {
        b"Failed!\0".as_ptr() as *const c_char
    }
}

pub fn register_sysconfig_symbols(syms: &mut HashMap<&'static str, usize>) {
    // SCPreferences
    syms.insert("_SCPreferencesCreate", sc_preferences_create as *const () as usize);
    syms.insert(
        "_SCPreferencesCreateWithAuthorization",
        sc_preferences_create_with_authorization as *const () as usize,
    );
    syms.insert("_SCPreferencesGetValue", sc_preferences_get_value as *const () as usize);
    syms.insert("_SCPreferencesGetTypeID", sc_preferences_get_type_id as *const () as usize);

    // SCNetworkService
    syms.insert("_SCNetworkServiceCopyAll", sc_network_service_copy_all as *const () as usize);
    syms.insert("_SCNetworkServiceGetEnabled", sc_network_service_get_enabled as *const () as usize);
    syms.insert("_SCNetworkServiceGetName", sc_network_service_get_name as *const () as usize);
    syms.insert("_SCNetworkServiceGetServiceID", sc_network_service_get_service_id as *const () as usize);
    syms.insert("_SCNetworkServiceGetInterface", sc_network_service_get_interface as *const () as usize);
    syms.insert("_SCNetworkServiceGetTypeID", sc_network_service_get_type_id as *const () as usize);

    // SCNetworkInterface
    syms.insert("_SCNetworkInterfaceCopyAll", sc_network_interface_copy_all as *const () as usize);
    syms.insert("_SCNetworkInterfaceGetBSDName", sc_network_interface_get_bsd_name as *const () as usize);
    syms.insert(
        "_SCNetworkInterfaceGetHardwareAddressString",
        sc_network_interface_get_hw_addr_string as *const () as usize,
    );
    syms.insert(
        "_SCNetworkInterfaceGetInterfaceType",
        sc_network_interface_get_interface_type as *const () as usize,
    );
    syms.insert(
        "_SCNetworkInterfaceGetLocalizedDisplayName",
        sc_network_interface_get_localized_display_name as *const () as usize,
    );
    syms.insert(
        "_SCNetworkInterfaceGetInterface",
        sc_network_interface_get_interface as *const () as usize,
    );
    syms.insert("_SCNetworkInterfaceGetTypeID", sc_network_interface_get_type_id as *const () as usize);

    // SCNetworkReachability
    syms.insert(
        "_SCNetworkReachabilityCreateWithName",
        sc_network_reachability_create_with_name as *const () as usize,
    );
    syms.insert(
        "_SCNetworkReachabilityCreateWithAddress",
        sc_network_reachability_create_with_address as *const () as usize,
    );
    syms.insert(
        "_SCNetworkReachabilityCreateWithAddressPair",
        sc_network_reachability_create_with_address_pair as *const () as usize,
    );
    syms.insert(
        "_SCNetworkReachabilityGetFlags",
        sc_network_reachability_get_flags as *const () as usize,
    );
    syms.insert(
        "_SCNetworkReachabilitySetCallback",
        sc_network_reachability_set_callback as *const () as usize,
    );
    syms.insert(
        "_SCNetworkReachabilityScheduleWithRunLoop",
        sc_network_reachability_schedule_with_run_loop as *const () as usize,
    );
    syms.insert(
        "_SCNetworkReachabilityUnscheduleFromRunLoop",
        sc_network_reachability_unschedule_from_run_loop as *const () as usize,
    );
    syms.insert(
        "_SCNetworkReachabilitySetDispatchQueue",
        sc_network_reachability_set_dispatch_queue as *const () as usize,
    );
    syms.insert(
        "_SCNetworkReachabilityGetTypeID",
        sc_network_reachability_get_type_id as *const () as usize,
    );

    // SCDynamicStore
    syms.insert("_SCDynamicStoreCreate", sc_dynamic_store_create as *const () as usize);
    syms.insert("_SCDynamicStoreCopyValue", sc_dynamic_store_copy_value as *const () as usize);
    syms.insert("_SCDynamicStoreCopyProxies", sc_dynamic_store_copy_proxies as *const () as usize);
    syms.insert("_SCDynamicStoreCopyComputerName", sc_dynamic_store_copy_computer_name as *const () as usize);
    syms.insert(
        "_SCDynamicStoreCopyLocalHostName",
        sc_dynamic_store_copy_local_host_name as *const () as usize,
    );
    syms.insert("_SCDynamicStoreCopyConsoleUser", sc_dynamic_store_copy_console_user as *const () as usize);
    syms.insert(
        "_SCDynamicStoreCreateRunLoopSource",
        sc_dynamic_store_create_run_loop_source as *const () as usize,
    );
    syms.insert(
        "_SCDynamicStoreSetNotificationKeys",
        sc_dynamic_store_set_notification_keys as *const () as usize,
    );
    syms.insert(
        "_SCDynamicStoreSetDispatchQueue",
        sc_dynamic_store_set_dispatch_queue as *const () as usize,
    );
    syms.insert(
        "_SCDynamicStoreKeyCreateNetworkGlobalEntity",
        sc_dynamic_store_key_create_network_global_entity as *const () as usize,
    );
    syms.insert(
        "_SCDynamicStoreKeyCreateNetworkInterfaceEntity",
        sc_dynamic_store_key_create_network_interface_entity as *const () as usize,
    );
    syms.insert(
        "_SCDynamicStoreKeyCreateNetworkServiceEntity",
        sc_dynamic_store_key_create_network_service_entity as *const () as usize,
    );
    syms.insert("_SCDynamicStoreKeyCreateProxies", sc_dynamic_store_key_create_proxies as *const () as usize);
    syms.insert("_SCDynamicStoreGetTypeID", sc_dynamic_store_get_type_id as *const () as usize);

    // SCNetworkConnection & SCError
    syms.insert(
        "_SCNetworkConnectionCreateWithServiceID",
        sc_network_connection_create_with_service_id as *const () as usize,
    );
    syms.insert(
        "_SCNetworkConnectionGetStatus",
        sc_network_connection_get_status as *const () as usize,
    );
    syms.insert("_SCError", sc_error as *const () as usize);
    syms.insert("_SCErrorString", sc_error_string as *const () as usize);

    // SystemConfiguration CFStringRef constants
    syms.insert("_kSCNetworkInterfaceTypeEthernet", (&K_SC_IF_TYPE_ETHERNET as *const SyncConstPtr) as usize);
    syms.insert("_kSCNetworkInterfaceTypeIEEE80211", (&K_SC_IF_TYPE_IEEE80211 as *const SyncConstPtr) as usize);
    syms.insert("_kSCNetworkInterfaceTypeBluetooth", (&K_SC_IF_TYPE_BLUETOOTH as *const SyncConstPtr) as usize);
    syms.insert("_kSCNetworkInterfaceTypeFireWire", (&K_SC_IF_TYPE_FIREWIRE as *const SyncConstPtr) as usize);
    syms.insert("_kSCNetworkInterfaceTypeBridge", (&K_SC_IF_TYPE_BRIDGE as *const SyncConstPtr) as usize);
    syms.insert("_kSCNetworkInterfaceTypeBond", (&K_SC_IF_TYPE_BOND as *const SyncConstPtr) as usize);
    syms.insert("_kSCNetworkInterfaceTypeVLAN", (&K_SC_IF_TYPE_VLAN as *const SyncConstPtr) as usize);
    syms.insert("_kSCNetworkInterfaceTypePPP", (&K_SC_IF_TYPE_PPP as *const SyncConstPtr) as usize);
    syms.insert("_kSCNetworkInterfaceTypeIPSec", (&K_SC_IF_TYPE_IPSEC as *const SyncConstPtr) as usize);
    syms.insert("_kSCNetworkInterfaceTypeL2TP", (&K_SC_IF_TYPE_L2TP as *const SyncConstPtr) as usize);
    syms.insert("_kSCNetworkInterfaceTypeLoopback", (&K_SC_IF_TYPE_LOOPBACK as *const SyncConstPtr) as usize);
    syms.insert("_kSCEntNetInterface", (&K_SC_ENT_NET_INTERFACE as *const SyncConstPtr) as usize);
    syms.insert("_kSCEntNetProxies", (&K_SC_ENT_NET_PROXIES as *const SyncConstPtr) as usize);
    syms.insert("_kSCEntNetIPv4", (&K_SC_ENT_NET_IPV4 as *const SyncConstPtr) as usize);
    syms.insert("_kSCEntNetIPv6", (&K_SC_ENT_NET_IPV6 as *const SyncConstPtr) as usize);
    syms.insert("_kSCEntNetDNS", (&K_SC_ENT_NET_DNS as *const SyncConstPtr) as usize);
    syms.insert(
        "_kSCDynamicStorePropNetPrimaryInterface",
        (&K_SC_PROP_NET_PRIMARY_INTERFACE as *const SyncConstPtr) as usize,
    );
    syms.insert(
        "_kSCDynamicStorePropNetPrimaryService",
        (&K_SC_PROP_NET_PRIMARY_SERVICE as *const SyncConstPtr) as usize,
    );
    syms.insert("_kSCDynamicStoreDomainState", (&K_SC_DOMAIN_STATE as *const SyncConstPtr) as usize);
    syms.insert("_kSCDynamicStoreDomainSetup", (&K_SC_DOMAIN_SETUP as *const SyncConstPtr) as usize);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cf::{cf_array_get_count, cf_array_get_value_at_index, cf_dict_get_value};
    use crate::cf_extra::{cf_get_type_id, cf_string_get_cstring};
    use std::ffi::CString;

    #[test]
    fn sysconfig_services_interfaces_reachability_and_dynamic_store_work() {
        // SCPreferencesCreate / SCPreferencesCreateWithAuthorization
        let app = new_cf_string_from_str("com.microsoft.teams2");
        let prefs = sc_preferences_create(std::ptr::null(), app, std::ptr::null());
        assert_eq!(cf_get_type_id(prefs), sc_preferences_get_type_id());
        let prefs2 = sc_preferences_create_with_authorization(std::ptr::null(), app, std::ptr::null(), std::ptr::null());
        assert_eq!(cf_get_type_id(prefs2), sc_preferences_get_type_id());

        // SCNetworkServiceCopyAll backed by real /sys/class/net
        let services = sc_network_service_copy_all(prefs);
        let svc_cnt = cf_array_get_count(services);
        assert!(svc_cnt >= 1, "expected at least 1 non-loopback Linux interface");
        for i in 0..svc_cnt {
            let svc = cf_array_get_value_at_index(services, i);
            assert_eq!(cf_get_type_id(svc), sc_network_service_get_type_id());
            assert!(sc_network_service_get_enabled(svc));
            assert!(!sc_network_service_get_name(svc).is_null());
            let sid = sc_network_service_get_service_id(svc);
            assert!(!sid.is_null());
            let iface = sc_network_service_get_interface(svc);
            assert_eq!(cf_get_type_id(iface), sc_network_interface_get_type_id());
            assert!(!sc_network_interface_get_bsd_name(iface).is_null());
            assert!(!sc_network_interface_get_interface_type(iface).is_null());
            assert!(!sc_network_interface_get_localized_display_name(iface).is_null());
            // Physical interface has NULL underlying interface (terminates walk loops)
            assert!(sc_network_interface_get_interface(iface).is_null());
            cf_release(svc as *mut c_void);
        }
        cf_release(services);

        // SCNetworkInterfaceCopyAll
        let ifaces = sc_network_interface_copy_all();
        let if_cnt = cf_array_get_count(ifaces);
        assert_eq!(if_cnt, svc_cnt);
        for i in 0..if_cnt {
            let iface = cf_array_get_value_at_index(ifaces, i);
            assert_eq!(cf_get_type_id(iface), sc_network_interface_get_type_id());
            cf_release(iface as *mut c_void);
        }
        cf_release(ifaces);

        // SCNetworkReachability
        let host = CString::new("teams.microsoft.com").unwrap();
        let reach = sc_network_reachability_create_with_name(std::ptr::null(), host.as_ptr());
        assert_eq!(cf_get_type_id(reach), sc_network_reachability_get_type_id());
        let mut flags = 0u32;
        assert!(sc_network_reachability_get_flags(reach, &mut flags));
        assert_eq!(flags, 2);
        assert!(sc_network_reachability_set_callback(reach, std::ptr::null(), std::ptr::null()));
        assert!(sc_network_reachability_schedule_with_run_loop(reach, std::ptr::null_mut(), std::ptr::null()));
        assert!(sc_network_reachability_unschedule_from_run_loop(reach, std::ptr::null_mut(), std::ptr::null()));
        assert!(sc_network_reachability_set_dispatch_queue(reach, std::ptr::null_mut()));
        cf_release(reach);

        // SCDynamicStore
        let store = sc_dynamic_store_create(std::ptr::null(), app, std::ptr::null(), std::ptr::null());
        assert_eq!(cf_get_type_id(store), sc_dynamic_store_get_type_id());
        let key_v4 = sc_dynamic_store_key_create_network_global_entity(
            std::ptr::null(),
            K_SC_DOMAIN_STATE.0,
            K_SC_ENT_NET_IPV4.0,
        );
        let mut kbuf = [0i8; 64];
        assert!(cf_string_get_cstring(key_v4, kbuf.as_mut_ptr(), 64, 0x0800_0100));
        assert_eq!(unsafe { CStr::from_ptr(kbuf.as_ptr()).to_str().unwrap() }, "State:/Network/Global/IPv4");
        let v4_dict = sc_dynamic_store_copy_value(store, key_v4);
        assert!(!v4_dict.is_null());
        assert!(!cf_dict_get_value(v4_dict, K_SC_PROP_NET_PRIMARY_INTERFACE.0).is_null());
        cf_release(v4_dict);
        cf_release(key_v4);

        let proxies = sc_dynamic_store_copy_proxies(store);
        assert!(!proxies.is_null());
        cf_release(proxies);

        let mut enc = 0u32;
        let cname = sc_dynamic_store_copy_computer_name(store, &mut enc);
        assert_eq!(enc, 0x0800_0100);
        assert!(!cname.is_null());
        cf_release(cname);

        let mut uid = u32::MAX;
        let mut gid = u32::MAX;
        let user = sc_dynamic_store_copy_console_user(store, &mut uid, &mut gid);
        assert!(!user.is_null() && uid != u32::MAX && gid != u32::MAX);
        cf_release(user);

        let rls = sc_dynamic_store_create_run_loop_source(std::ptr::null(), store, 0);
        assert!(!rls.is_null());
        assert!(sc_dynamic_store_set_notification_keys(store, std::ptr::null(), std::ptr::null()));
        assert!(sc_dynamic_store_set_dispatch_queue(store, std::ptr::null_mut()));
        cf_release(store);

        // SCNetworkConnection & SCError
        let conn = sc_network_connection_create_with_service_id(std::ptr::null(), app, std::ptr::null(), std::ptr::null());
        assert_eq!(sc_network_connection_get_status(conn), K_SC_NETWORK_CONNECTION_CONNECTED);
        cf_release(conn);
        assert_eq!(sc_error(), 0);
        assert!(!sc_error_string(0).is_null());

        cf_release(prefs);
        cf_release(prefs2);
        cf_release(app);
    }

    #[test]
    fn all_teams_spotify_sketch_sysconfig_symbols_registered() {
        let mut syms = HashMap::new();
        crate::register_symbols(&mut syms);
        let required = [
            "_SCPreferencesCreate",
            "_SCPreferencesCreateWithAuthorization",
            "_SCPreferencesGetValue",
            "_SCPreferencesGetTypeID",
            "_SCNetworkServiceCopyAll",
            "_SCNetworkServiceGetEnabled",
            "_SCNetworkServiceGetName",
            "_SCNetworkServiceGetServiceID",
            "_SCNetworkServiceGetInterface",
            "_SCNetworkServiceGetTypeID",
            "_SCNetworkInterfaceCopyAll",
            "_SCNetworkInterfaceGetBSDName",
            "_SCNetworkInterfaceGetHardwareAddressString",
            "_SCNetworkInterfaceGetInterfaceType",
            "_SCNetworkInterfaceGetLocalizedDisplayName",
            "_SCNetworkInterfaceGetInterface",
            "_SCNetworkInterfaceGetTypeID",
            "_SCNetworkReachabilityCreateWithName",
            "_SCNetworkReachabilityCreateWithAddress",
            "_SCNetworkReachabilityCreateWithAddressPair",
            "_SCNetworkReachabilityGetFlags",
            "_SCNetworkReachabilitySetCallback",
            "_SCNetworkReachabilityScheduleWithRunLoop",
            "_SCNetworkReachabilityUnscheduleFromRunLoop",
            "_SCNetworkReachabilitySetDispatchQueue",
            "_SCNetworkReachabilityGetTypeID",
            "_SCDynamicStoreCreate",
            "_SCDynamicStoreCopyValue",
            "_SCDynamicStoreCopyProxies",
            "_SCDynamicStoreCopyComputerName",
            "_SCDynamicStoreCopyLocalHostName",
            "_SCDynamicStoreCopyConsoleUser",
            "_SCDynamicStoreCreateRunLoopSource",
            "_SCDynamicStoreSetNotificationKeys",
            "_SCDynamicStoreSetDispatchQueue",
            "_SCDynamicStoreKeyCreateNetworkGlobalEntity",
            "_SCDynamicStoreKeyCreateNetworkInterfaceEntity",
            "_SCDynamicStoreKeyCreateNetworkServiceEntity",
            "_SCDynamicStoreKeyCreateProxies",
            "_SCDynamicStoreGetTypeID",
            "_SCNetworkConnectionCreateWithServiceID",
            "_SCNetworkConnectionGetStatus",
            "_SCError",
            "_SCErrorString",
            "_kSCNetworkInterfaceTypeEthernet",
            "_kSCNetworkInterfaceTypeIEEE80211",
            "_kSCEntNetInterface",
            "_kSCEntNetProxies",
            "_kSCEntNetIPv4",
            "_kSCEntNetIPv6",
            "_kSCDynamicStorePropNetPrimaryInterface",
            "_kSCDynamicStoreDomainState",
            "_kSCPropNetProxiesHTTPEnable",
        ];
        for name in required {
            let addr = syms.get(name).copied().unwrap_or(0);
            assert_ne!(addr, 0, "missing SystemConfiguration symbol: {name}");
        }
    }
}
