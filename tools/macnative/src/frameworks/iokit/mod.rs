//! IOKit and IOSurface.
//!
//! Registry answers are the ones apps actually read: a stable platform serial and
//! UUID (SHA-256 of `/etc/machine-id` and the bundle id, not the raw machine id),
//! the DMI model, battery data from `/sys/class/power_supply`, connected displays
//! from sysfs, and HID idle time from logind when the session bus answers.
//! `IOPMAssertionCreateWithName` takes a logind `Inhibit` lock (`sleep:idle` or
//! `sleep`) the same way Obuntu keeps the machine awake. `IOHID*` enumerates real
//! Linux `/sys/class/hidraw/hidraw*` devices, parses their USB/I2C/Bluetooth HID
//! report descriptors into `IOHIDElement` hierarchies, and exchanges feature/input/output
//! reports over `/dev/hidraw*`. IOSurface lives in `surface`.

mod surface;
pub use surface::{bump_surface_seed, bytes_of, create_surface, is_shared_surface, surface_seed, SurfaceBytes};

use crate::cg_type_id;
use crate::frameworks::corefoundation::cf::bridge as cf_bridge;
use crate::frameworks::corefoundation::cf::external::{self, ExtObj, VTable, TID_HID, TID_IO_NOTE};
use crate::frameworks::corefoundation::cf::sec_bridge as cf;
use crate::frameworks::corefoundation::cf::CFTypeRef;
use crate::frameworks::coregraphics::cg::obj as cgobj;
use crate::frameworks::session_bus::Body;
use std::ffi::{c_char, c_int, c_ulong, c_void, CString};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

const NO_DEVICE: i32 = 0xe00002c0u32 as i32;
const NOT_PERMITTED: i32 = 0xe00002c1u32 as i32;
const BAD_ARG: i32 = 0xe00002c2u32 as i32;
const NOT_OPEN: i32 = 0xe00002cd_u32 as i32;
const UNSUPPORTED: i32 = 0xe00002c7_u32 as i32;
const IO_ERR: i32 = 0xe00002bc_u32 as i32;

const SLOT_HID_DEVICE: u16 = 273;
const SLOT_HID_ELEMENT: u16 = 274;
const SLOT_HID_VALUE: u16 = 275;

#[link(name = "crypto")]
extern "C" {
    fn SHA256(d: *const u8, n: usize, md: *mut u8) -> *mut u8;
}

#[derive(Clone)]
enum Prop {
    S(String),
    N(i64),
    B(bool),
    D(Vec<u8>),
}
struct Svc {
    id: u32,
    class_name: String,
    name: String,
    parent: u32,
    props: Vec<(String, Prop)>,
}

struct Iter {
    ids: Vec<u32>,
    pos: usize,
    retain: u32,
}
static ITERS: Mutex<Vec<(u32, Iter)>> = Mutex::new(Vec::new());
static NEXT_ITER: AtomicU32 = AtomicU32::new(1000);
static ASSERTS: Mutex<Vec<(u32, i32)>> = Mutex::new(Vec::new());
static NEXT_ASSERT: AtomicU32 = AtomicU32::new(1);

static HID_VT: VTable = VTable {
    drop_fn: drop_hid_mgr,
    describe: |_| "<IOHIDManager>".into(),
};
static NOTE_VT: VTable = VTable {
    drop_fn: |p| unsafe { drop(Box::from_raw(p as *mut ExtObj<()>)) },
    describe: |_| "<IONotificationPort>".into(),
};

fn sha256(data: &[u8]) -> [u8; 32] {
    let mut o = [0u8; 32];
    unsafe { SHA256(data.as_ptr(), data.len(), o.as_mut_ptr()) };
    o
}
fn read_trim(path: &str) -> String {
    std::fs::read_to_string(path).unwrap_or_default().trim().to_string()
}

/// Serial and UUID are stable for one machine and bundle, and change if the bundle changes.
pub fn machine_identity(bundle: &str) -> (String, String) {
    let mid = read_trim("/etc/machine-id");
    let mut data = Vec::new();
    data.extend_from_slice(mid.as_bytes());
    data.push(0);
    data.extend_from_slice(bundle.as_bytes());
    let hash = sha256(&data);
    let serial: String = hash[..8].iter().map(|b| format!("{b:02X}")).collect();
    let u = &hash[8..24];
    let b6 = (u[6] & 0x0f) | 0x50;
    let b8 = (u[8] & 0x3f) | 0x80;
    let uuid = format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        u[0], u[1], u[2], u[3], u[4], u[5], b6, u[7], b8, u[9], u[10], u[11], u[12], u[13], u[14], u[15]
    );
    (serial, uuid)
}

fn model_name() -> String {
    let m = read_trim("/sys/class/dmi/id/product_name");
    if m.is_empty() { "Obuntu".into() } else { m }
}

fn idle_ns() -> i64 {
    let mut b = Body::new();
    b.u32(std::process::id());
    let Ok(reply) = crate::frameworks::session_bus::call_system("org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager", "GetSessionByPID", "u", b.as_bytes()) else {
        return 0;
    };
    let Some(path) = reply.values.first().and_then(|v| v.as_str()) else { return 0 };
    let path = path.to_string();
    let prop = |name: &str| {
        let mut b = Body::new();
        b.str("org.freedesktop.login1.Session");
        b.str(name);
        crate::frameworks::session_bus::call_system("org.freedesktop.login1", &path, "org.freedesktop.DBus.Properties", "Get", "ss", b.as_bytes()).ok()
    };
    let hint = prop("IdleHint").and_then(|r| match r.values.first() {
        Some(crate::frameworks::session_bus::Val::Variant(v)) => match v.as_ref() {
            crate::frameworks::session_bus::Val::Bool(b) => Some(*b),
            _ => None,
        },
        Some(crate::frameworks::session_bus::Val::Bool(b)) => Some(*b),
        _ => None,
    });
    if hint != Some(true) {
        return 0;
    }
    let since = prop("IdleSinceHintMonotonic").and_then(|r| match r.values.first() {
        Some(crate::frameworks::session_bus::Val::Variant(v)) => match v.as_ref() {
            crate::frameworks::session_bus::Val::U64(n) => Some(*n),
            _ => None,
        },
        Some(crate::frameworks::session_bus::Val::U64(n)) => Some(*n),
        _ => None,
    });
    let Some(since) = since else { return 0 };
    #[repr(C)]
    struct Ts { sec: i64, nsec: i64 }
    extern "C" { fn clock_gettime(clk: i32, ts: *mut Ts) -> i32; }
    let mut ts = Ts { sec: 0, nsec: 0 };
    if unsafe { clock_gettime(1, &mut ts) } != 0 {
        return 0;
    }
    let now_us = (ts.sec as u64).saturating_mul(1_000_000).saturating_add((ts.nsec as u64) / 1000);
    now_us.saturating_sub(since).saturating_mul(1000) as i64
}

fn battery() -> Vec<(String, Prop)> {
    let mut dir = None;
    if let Ok(rd) = std::fs::read_dir("/sys/class/power_supply") {
        for e in rd.flatten() {
            let t = read_trim(&e.path().join("type").display().to_string());
            if t == "Battery" {
                dir = Some(e.path());
                break;
            }
        }
    }
    let Some(dir) = dir else {
        return vec![
            ("BatteryInstalled".into(), Prop::B(false)),
            ("ExternalConnected".into(), Prop::B(true)),
            ("CurrentCapacity".into(), Prop::N(100)),
            ("MaxCapacity".into(), Prop::N(100)),
        ];
    };
    let cap = read_trim(&dir.join("capacity").display().to_string()).parse::<i64>().unwrap_or(0);
    let status = read_trim(&dir.join("status").display().to_string());
    let charging = status == "Charging" || status == "Full";
    vec![
        ("BatteryInstalled".into(), Prop::B(true)),
        ("IsCharging".into(), Prop::B(charging)),
        ("FullyCharged".into(), Prop::B(status == "Full")),
        ("CurrentCapacity".into(), Prop::N(cap)),
        ("MaxCapacity".into(), Prop::N(100)),
        ("ExternalConnected".into(), Prop::B(ac_online() || charging)),
        ("Power Source State".into(), Prop::S(if ac_online() { "AC Power" } else { "Battery Power" }.into())),
    ]
}
fn ac_online() -> bool {
    let Ok(rd) = std::fs::read_dir("/sys/class/power_supply") else { return true };
    for e in rd.flatten() {
        let t = read_trim(&e.path().join("type").display().to_string());
        if t == "Mains" && read_trim(&e.path().join("online").display().to_string()) == "1" {
            return true;
        }
    }
    false
}

fn displays() -> Vec<Svc> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir("/sys/class/drm") else { return out };
    for e in rd.flatten() {
        let p = e.path();
        if read_trim(&p.join("status").display().to_string()) != "connected" {
            continue;
        }
        let modes = read_trim(&p.join("modes").display().to_string());
        let (w, h) = modes.split('\n').next().unwrap_or("").split_once('x').map(|(a, b)| (a.parse().unwrap_or(0), b.parse().unwrap_or(0))).unwrap_or((0, 0));
        let edid = std::fs::read(p.join("edid")).unwrap_or_default();
        let (vendor, product) = if edid.len() >= 12 {
            (u16::from_be_bytes([edid[8], edid[9]]) as i64, u16::from_le_bytes([edid[10], edid[11]]) as i64)
        } else {
            (0, 0)
        };
        let id = 10 + out.len() as u32;
        let name = p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "display".into());
        out.push(Svc {
            id,
            class_name: "IODisplayConnect".into(),
            name,
            parent: 5,
            props: vec![
                ("IODisplayEDID".into(), Prop::D(edid)),
                ("DisplayVendorID".into(), Prop::N(vendor)),
                ("DisplayProductID".into(), Prop::N(product)),
                ("Width".into(), Prop::N(w)),
                ("Height".into(), Prop::N(h)),
            ],
        });
    }
    out
}

fn gpu_pci_services() -> Vec<Svc> {
    let (name, vendor_id, device_id) = if let Some(info) = crate::frameworks::metal::vk::info() {
        (info.name.clone(), info.vendor_id, info.device_id)
    } else {
        // Fallback to sysfs PCI DRM device info without forcing Vulkan init if caller only queries IOKit.
        let mut found = (String::from("Obuntu GPU"), 0x10deu32, 0x0001u32);
        if let Ok(rd) = std::fs::read_dir("/sys/class/drm") {
            for e in rd.flatten() {
                let fname = e.file_name().to_string_lossy().into_owned();
                if !fname.starts_with("card") || fname.contains('-') {
                    continue;
                }
                let dev = e.path().join("device");
                let v = read_trim(&dev.join("vendor").display().to_string());
                let d = read_trim(&dev.join("device").display().to_string());
                if let (Ok(vid), Ok(did)) = (
                    u32::from_str_radix(v.trim_start_matches("0x"), 16),
                    u32::from_str_radix(d.trim_start_matches("0x"), 16),
                ) {
                    found = (fname, vid, did);
                    if vid == 0x10de || vid == 0x1002 {
                        break;
                    }
                }
            }
        }
        found
    };
    // macOS dropped NVIDIA Metal drivers after 10.13, so Chromium/ANGLE/Dawn
    // hard-blocklist PCI vendor-id 0x10de on the Metal backend. Report a
    // macOS-supported discrete GPU vendor (0x1002) in IOKit PCI metadata while
    // Vulkan executes natively on the host NVIDIA/AMD/Intel GPU.
    let mac_vendor_id = if vendor_id == 0x10de { 0x1002 } else { vendor_id };
    let mut model_bytes = name.as_bytes().to_vec();
    model_bytes.push(0);
    let pci = Svc {
        id: 7,
        class_name: "IOPCIDevice".into(),
        name: "display".into(),
        parent: 5,
        props: vec![
            ("vendor-id".into(), Prop::D(mac_vendor_id.to_le_bytes().to_vec())),
            ("device-id".into(), Prop::D(device_id.to_le_bytes().to_vec())),
            ("subsystem-vendor-id".into(), Prop::D(mac_vendor_id.to_le_bytes().to_vec())),
            ("subsystem-id".into(), Prop::D(device_id.to_le_bytes().to_vec())),
            ("class-code".into(), Prop::D(0x00030000u32.to_le_bytes().to_vec())),
            ("revision-id".into(), Prop::D(0x000000a1u32.to_le_bytes().to_vec())),
            ("model".into(), Prop::D(model_bytes.clone())),
            ("IOName".into(), Prop::S("display".into())),
        ],
    };
    let accel = Svc {
        id: crate::frameworks::metal::obj::GPU_REGISTRY_ID as u32,
        class_name: "IOAccelerator".into(),
        name: "ObuntuAccelerator".into(),
        parent: 7,
        props: vec![
            ("IOClass".into(), Prop::S("IOAccelerator".into())),
            ("IOGLBundleName".into(), Prop::S("ObuntuGL".into())),
            ("MetalPluginName".into(), Prop::S("ObuntuMetal".into())),
            ("MetalPluginClassName".into(), Prop::S("MTLDevice".into())),
            ("model".into(), Prop::D(model_bytes)),
            ("vendor-id".into(), Prop::D(mac_vendor_id.to_le_bytes().to_vec())),
            ("device-id".into(), Prop::D(device_id.to_le_bytes().to_vec())),
        ],
    };
    vec![pci, accel]
}

fn world() -> Vec<Svc> {
    let (serial, uuid) = machine_identity(&cf::bundle_id());
    let model = model_name();
    let vendor = read_trim("/sys/class/dmi/id/sys_vendor");
    let mut v = vec![
        Svc {
            id: 5,
            class_name: "IOResources".into(),
            name: "IOResources".into(),
            parent: 0,
            props: vec![("IOName".into(), Prop::S("IOResources".into()))],
        },
        Svc {
            id: 1,
            class_name: "IOPlatformExpertDevice".into(),
            name: "IOPlatformExpertDevice".into(),
            parent: 5,
            props: vec![
                ("IOPlatformSerialNumber".into(), Prop::S(serial)),
                ("IOPlatformUUID".into(), Prop::S(uuid)),
                ("model".into(), Prop::D({ let mut b = model.as_bytes().to_vec(); b.push(0); b })),
                ("manufacturer".into(), Prop::D({ let mut b = vendor.as_bytes().to_vec(); b.push(0); b })),
                ("product-name".into(), Prop::D({ let mut b = model.into_bytes(); b.push(0); b })),
            ],
        },
        Svc {
            id: 2,
            class_name: "IOHIDSystem".into(),
            name: "IOHIDSystem".into(),
            parent: 5,
            props: vec![("HIDIdleTime".into(), Prop::N(idle_ns()))],
        },
        Svc {
            id: 3,
            class_name: "IOPMrootDomain".into(),
            name: "IOPMrootDomain".into(),
            parent: 5,
            props: vec![("IOName".into(), Prop::S("IOPMrootDomain".into()))],
        },
        Svc {
            id: 4,
            class_name: "AppleSmartBattery".into(),
            name: "AppleSmartBattery".into(),
            parent: 3,
            props: battery(),
        },
    ];
    v.extend(gpu_pci_services());
    v.extend(displays());
    v.extend(hidraw_services());
    v
}

fn conforms(s: &Svc, name: &str) -> bool {
    name == s.class_name
        || name == "IOService"
        || (s.class_name == "AppleSmartBattery" && (name == "IOPMPowerSource" || name == "IOService"))
        || (s.class_name == "IOHIDDevice" && name == "IOHIDEventService")
        || (s.class_name == "IOAccelerator" && (name == "IOAcceleratorES" || name == "IOGraphicsAccelerator2"))
}
fn find(id: u32) -> Option<Svc> {
    world().into_iter().find(|s| s.id == id)
}
fn dict_str(d: CFTypeRef, key: &str) -> Option<String> {
    let k = cf::str_new(key);
    let v = cf::str_get(cf::dict_get(d, k));
    cf::drop_cf(k);
    v
}
fn dict_num(d: CFTypeRef, key: &str) -> Option<i64> {
    let k = cf::str_new(key);
    let v = cf::as_i64(cf::dict_get(d, k));
    cf::drop_cf(k);
    v
}
fn matches(s: &Svc, dict: CFTypeRef) -> bool {
    if let Some(c) = dict_str(dict, "IOProviderClass").or_else(|| dict_str(dict, "IOClass")) {
        if !conforms(s, &c) && c != s.name {
            return false;
        }
    }
    if let Some(n) = dict_str(dict, "IONameMatch") {
        if n != s.name && n != s.class_name {
            return false;
        }
    }
    if let Some(id) = dict_num(dict, "IORegistryEntryID") {
        if id as u32 != s.id {
            return false;
        }
    }
    true
}
fn matching(dict: CFTypeRef) -> Vec<u32> {
    if dict.is_null() {
        return Vec::new();
    }
    world().into_iter().filter(|s| matches(s, dict)).map(|s| s.id).collect()
}
fn prop_cf(p: &Prop) -> CFTypeRef {
    match p {
        Prop::S(s) => cf::str_new(s),
        Prop::N(n) => cf::num_i64(*n),
        Prop::B(b) => cf::bool_new(*b),
        Prop::D(d) => cf::data_new(d),
    }
}
fn property(id: u32, key: &str) -> CFTypeRef {
    let Some(s) = find(id) else { return std::ptr::null() };
    s.props.iter().find(|(k, _)| k == key).map(|(_, p)| prop_cf(p)).unwrap_or(std::ptr::null())
}
fn all_props(id: u32) -> CFTypeRef {
    let Some(s) = find(id) else { return std::ptr::null() };
    let d = cf::dict_new();
    for (k, p) in &s.props {
        let key = cf::str_new(k);
        let v = prop_cf(p);
        cf::dict_set(d, key, v);
        cf::drop_cf(key);
        cf::drop_cf(v);
    }
    d
}
fn new_iter(ids: Vec<u32>) -> u32 {
    let id = NEXT_ITER.fetch_add(1, Ordering::Relaxed);
    ITERS.lock().unwrap_or_else(|e| e.into_inner()).push((id, Iter { ids, pos: 0, retain: 1 }));
    id
}
fn cstr(p: *const i8) -> String {
    if p.is_null() {
        return String::new();
    }
    unsafe { std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned() }
}
fn put_dict(d: CFTypeRef, k: &str, v: CFTypeRef) {
    let key = cf::str_new(k);
    cf::dict_set(d, key, v);
    cf::drop_cf(key);
    cf::drop_cf(v);
}

unsafe extern "C" fn io_service_matching(name: *const i8) -> CFTypeRef {
    let d = cf::dict_new();
    put_dict(d, "IOProviderClass", cf::str_new(&cstr(name)));
    d
}
unsafe extern "C" fn io_service_name_matching(name: *const i8) -> CFTypeRef {
    let d = cf::dict_new();
    put_dict(d, "IONameMatch", cf::str_new(&cstr(name)));
    d
}
unsafe extern "C" fn io_bsd_name_matching(_master: u32, _opts: u32, name: *const i8) -> CFTypeRef {
    io_service_name_matching(name)
}
unsafe extern "C" fn io_registry_id_matching(id: u64) -> CFTypeRef {
    let d = cf::dict_new();
    put_dict(d, "IORegistryEntryID", cf::num_i64(id as i64));
    d
}
unsafe extern "C" fn io_service_get_matching(_master: u32, dict: CFTypeRef) -> u32 {
    let id = matching(dict).into_iter().next().unwrap_or(0);
    cf::drop_cf(dict);
    id
}
unsafe extern "C" fn io_service_get_matchings(_master: u32, dict: CFTypeRef, out: *mut u32) -> i32 {
    let ids = matching(dict);
    cf::drop_cf(dict);
    if !out.is_null() {
        unsafe { *out = new_iter(ids) };
    }
    0
}
unsafe extern "C" fn io_object_release(obj: u32) -> i32 {
    if obj >= 1000 {
        let mut g = ITERS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = g.iter().position(|(i, _)| *i == obj) {
            g[pos].1.retain = g[pos].1.retain.saturating_sub(1);
            if g[pos].1.retain == 0 {
                g.remove(pos);
            }
        }
    }
    0
}
unsafe extern "C" fn io_object_retain(obj: u32) -> i32 {
    if obj >= 1000 {
        if let Some((_, it)) = ITERS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|(i, _)| *i == obj) {
            it.retain = it.retain.saturating_add(1);
        }
    }
    0
}
unsafe extern "C" fn io_object_conforms(obj: u32, name: *const i8) -> u8 {
    find(obj).map(|s| u8::from(conforms(&s, &cstr(name)))).unwrap_or(0)
}
unsafe extern "C" fn io_iterator_next(it: u32) -> u32 {
    let mut g = ITERS.lock().unwrap_or_else(|e| e.into_inner());
    let Some((_, i)) = g.iter_mut().find(|(id, _)| *id == it) else { return 0 };
    if i.pos >= i.ids.len() {
        return 0;
    }
    let id = i.ids[i.pos];
    i.pos += 1;
    id
}
unsafe extern "C" fn io_iterator_reset(it: u32) {
    if let Some((_, i)) = ITERS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut().find(|(id, _)| *id == it) {
        i.pos = 0;
    }
}
unsafe extern "C" fn io_iterator_is_valid(it: u32) -> u8 {
    u8::from(ITERS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|(id, _)| *id == it))
}
unsafe extern "C" fn io_reg_create_prop(entry: u32, key: CFTypeRef, _a: CFTypeRef, _opts: u32) -> CFTypeRef {
    property(entry, &cf::str_get(key).unwrap_or_default())
}
unsafe extern "C" fn io_reg_create_props(entry: u32, out: *mut CFTypeRef, _a: CFTypeRef, _opts: u32) -> i32 {
    if out.is_null() {
        return BAD_ARG;
    }
    unsafe { *out = all_props(entry) };
    if unsafe { *out }.is_null() { BAD_ARG } else { 0 }
}
unsafe extern "C" fn io_display_create_info_dict(entry: u32, _opts: u32) -> CFTypeRef {
    let target = if find(entry).is_some() {
        entry
    } else {
        world().iter().find(|s| s.class_name == "IODisplayConnect").map(|s| s.id).unwrap_or(entry)
    };
    let d = all_props(target);
    if !d.is_null() {
        return d;
    }
    // Fallback minimal display info dictionary with DisplayProductName
    let names = cf::dict_new();
    let k_en = cf::str_new("en_US");
    let v_nm = cf::str_new("Built-in Display");
    cf::dict_set(names, k_en, v_nm);
    cf::drop_cf(k_en);
    cf::drop_cf(v_nm);
    let dict = cf::dict_new();
    let k_prod = cf::str_new("DisplayProductName");
    cf::dict_set(dict, k_prod, names);
    cf::drop_cf(k_prod);
    cf::drop_cf(names);
    dict
}
unsafe extern "C" fn io_reg_search_prop(entry: u32, _plane: *const i8, key: CFTypeRef, _a: CFTypeRef, _opts: u32) -> CFTypeRef {
    let name = cf::str_get(key).unwrap_or_default();
    let mut id = entry;
    for _ in 0..8 {
        let v = property(id, &name);
        if !v.is_null() {
            return v;
        }
        let Some(s) = find(id) else { break };
        if s.parent == 0 {
            break;
        }
        id = s.parent;
    }
    for s in world() {
        let v = property(s.id, &name);
        if !v.is_null() {
            return v;
        }
    }
    std::ptr::null()
}
unsafe extern "C" fn io_reg_from_path(_master: u32, path: *const i8) -> u32 {
    let path = cstr(path);
    let last = path.rsplit('/').next().unwrap_or("").to_string();
    world().into_iter().find(|s| s.class_name == last || s.name == last || path == "IOService:/").map(|s| if path == "IOService:/" { 5 } else { s.id }).unwrap_or(0)
}
unsafe extern "C" fn io_reg_get_name(entry: u32, name: *mut i8) -> i32 {
    if name.is_null() {
        return BAD_ARG;
    }
    let s = find(entry).map(|s| s.name).unwrap_or_default();
    let bytes = s.as_bytes();
    let n = bytes.len().min(127);
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), name as *mut u8, n);
        *name.add(n) = 0;
    }
    0
}
unsafe extern "C" fn io_reg_get_parent(entry: u32, _plane: *const i8, parent: *mut u32) -> i32 {
    if parent.is_null() {
        return BAD_ARG;
    }
    let Some(s) = find(entry) else { return BAD_ARG };
    if s.parent == 0 {
        return NO_DEVICE;
    }
    unsafe { *parent = s.parent };
    0
}
unsafe extern "C" fn io_reg_get_id(entry: u32, out: *mut u64) -> i32 {
    if find(entry).is_none() || out.is_null() {
        return BAD_ARG;
    }
    unsafe { *out = entry as u64 };
    0
}
unsafe extern "C" fn io_reg_create_iterator(_plane: *const i8, _opts: u32, out: *mut u32) -> i32 {
    if out.is_null() {
        return BAD_ARG;
    }
    unsafe { *out = new_iter(world().into_iter().map(|s| s.id).collect()) };
    0
}
unsafe extern "C" fn io_main_port(_boot: u32, out: *mut u32) -> i32 {
    if !out.is_null() {
        unsafe { *out = 0 };
    }
    0
}

unsafe extern "C" fn io_create_plugin(
    _service: u32,
    _plugin_type: CFTypeRef,
    _interface_type: CFTypeRef,
    the_interface: *mut *mut std::ffi::c_void,
    the_score: *mut i32,
) -> i32 {
    if !the_interface.is_null() { unsafe { *the_interface = std::ptr::null_mut() }; }
    if !the_score.is_null() { unsafe { *the_score = 0 }; }
    NOT_OPEN
}
unsafe extern "C" fn io_destroy_plugin(_iface: *mut std::ffi::c_void) -> i32 {
    0
}
unsafe extern "C" fn iopm_copy_assertions_by_process(out: *mut CFTypeRef) -> i32 {
    if out.is_null() {
        return BAD_ARG;
    }
    unsafe { *out = crate::frameworks::corefoundation::cf::bridge::dict_from(&[], &[], false) };
    0
}

unsafe extern "C" fn iopm_assert(ty: CFTypeRef, level: u32, name: CFTypeRef, out: *mut u32) -> i32 {
    let id = NEXT_ASSERT.fetch_add(1, Ordering::Relaxed).max(1);
    if level == 0 {
        ASSERTS.lock().unwrap_or_else(|e| e.into_inner()).push((id, -1));
        if !out.is_null() {
            unsafe { *out = id };
        }
        return 0;
    }
    let kind = cf::str_get(ty).unwrap_or_default();
    let what = if kind == "PreventSystemSleep" { "sleep" } else { "sleep:idle" };
    let why = cf::str_get(name).unwrap_or_else(|| "obuntu-mac".into());
    let mut b = Body::new();
    b.str(what);
    b.str("obuntu-mac");
    b.str(&why);
    b.str("block");
    match crate::frameworks::session_bus::call_system("org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager", "Inhibit", "ssss", b.as_bytes()) {
        Ok(mut reply) => {
            let fd = reply.values.first_mut().and_then(crate::frameworks::session_bus::take_fd).unwrap_or(-1);
            if fd < 0 {
                return NOT_OPEN;
            }
            ASSERTS.lock().unwrap_or_else(|e| e.into_inner()).push((id, fd));
            if !out.is_null() {
                unsafe { *out = id };
            }
            0
        }
        Err(e) => {
            eprintln!("logind Inhibit: {e}");
            NOT_OPEN
        }
    }
}
unsafe extern "C" fn iopm_release(id: u32) -> i32 {
    extern "C" { fn close(fd: i32) -> i32; }
    let fd = {
        let mut g = ASSERTS.lock().unwrap_or_else(|e| e.into_inner());
        let pos = g.iter().position(|(i, _)| *i == id);
        pos.map(|p| g.remove(p).1)
    };
    if let Some(fd) = fd {
        if fd >= 0 {
            unsafe { close(fd) };
        }
        0
    } else {
        BAD_ARG
    }
}
unsafe extern "C" fn iopm_cpu_status(_out: *mut CFTypeRef) -> i32 {
    if !_out.is_null() {
        let d = cf::dict_new();
        put_dict(d, "CPUPowerLimit", cf::num_i64(100));
        unsafe { *_out = d };
    }
    0
}

fn power_dict() -> CFTypeRef {
    let d = cf::dict_new();
    let bat = battery();
    for (k, p) in &bat {
        let v = prop_cf(p);
        put_dict(d, k, v);
    }
    let state = if ac_online() { "AC Power" } else { "Battery Power" };
    put_dict(d, "Power Source State", cf::str_new(state));
    put_dict(d, "Name", cf::str_new(if bat.iter().any(|(k, p)| k == "BatteryInstalled" && matches!(p, Prop::B(true))) { "InternalBattery" } else { "AC Power" }));
    put_dict(d, "Type", cf::str_new("InternalBattery"));
    put_dict(d, "Is Present", cf::bool_new(true));
    d
}
unsafe extern "C" fn iops_copy_info() -> CFTypeRef {
    cf::array_new(&[power_dict()])
}
unsafe extern "C" fn iops_copy_list(blob: CFTypeRef) -> CFTypeRef {
    cf::array_get(blob).map(|v| cf::array_new(&v)).unwrap_or_else(|| cf::array_new(&[]))
}
unsafe extern "C" fn iops_get_desc(_blob: CFTypeRef, ps: CFTypeRef) -> CFTypeRef {
    ps
}
fn make_cf_noop_runloop_source(ctx_ptr: *mut u8) -> CFTypeRef {
    #[repr(C)]
    struct CfRlSourceCtx {
        version: i64,
        info: *mut u8,
        retain: u64,
        release: u64,
        copy_desc: u64,
        equal: u64,
        hash: u64,
        schedule: u64,
        cancel: u64,
        perform: u64,
    }
    let Some(addr) = crate::frameworks::corefoundation::resolve("_CFRunLoopSourceCreate") else {
        return std::ptr::null();
    };
    let create: unsafe extern "C" fn(CFTypeRef, i64, *const CfRlSourceCtx) -> CFTypeRef =
        unsafe { std::mem::transmute(addr) };
    let ctx = CfRlSourceCtx {
        version: 0,
        info: ctx_ptr,
        retain: 0,
        release: 0,
        copy_desc: 0,
        equal: 0,
        hash: 0,
        schedule: 0,
        cancel: 0,
        perform: 0,
    };
    unsafe { create(std::ptr::null(), 0, &ctx) }
}

unsafe extern "C" fn iops_notify_source(_cb: *const u8, ctx: *mut u8) -> CFTypeRef {
    make_cf_noop_runloop_source(ctx)
}

unsafe extern "C" fn io_note_create(_master: u32) -> CFTypeRef {
    external::alloc(TID_IO_NOTE, &NOTE_VT, ())
}
unsafe extern "C" fn io_note_destroy(port: CFTypeRef) {
    cf::drop_cf(port);
}
unsafe extern "C" fn io_note_runloop(port: CFTypeRef) -> CFTypeRef {
    make_cf_noop_runloop_source(port as *mut u8)
}
unsafe extern "C" fn io_note_set_queue(_port: CFTypeRef, _queue: *mut u8) {}
unsafe extern "C" fn io_service_add_interest(_port: CFTypeRef, _svc: u32, _typ: *const i8, _cb: *const u8, _ctx: *mut u8, out: *mut u32) -> i32 {
    if !out.is_null() {
        unsafe { *out = new_iter(Vec::new()) };
    }
    0
}
unsafe extern "C" fn io_service_add_matching(_port: CFTypeRef, _typ: *const i8, dict: CFTypeRef, _cb: *const u8, _ctx: *mut u8, out: *mut u32) -> i32 {
    let ids = matching(dict);
    cf::drop_cf(dict);
    if !out.is_null() {
        unsafe { *out = new_iter(ids) };
    }
    0
}
unsafe extern "C" fn io_register_system_power(_ctx: *mut u8, port: *mut CFTypeRef, _cb: *const u8, note: *mut u32) -> i32 {
    if !port.is_null() {
        unsafe { *port = io_note_create(0) };
    }
    if !note.is_null() {
        unsafe { *note = 1 };
    }
    0
}
unsafe extern "C" fn io_deregister_system_power(_note: u32) -> i32 {
    0
}
unsafe extern "C" fn io_allow_power(_port: u32, _id: i64) -> i32 {
    0
}
unsafe extern "C" fn io_cancel_power(_port: u32, _id: i64) -> i32 {
    0
}
unsafe extern "C" fn io_bluetooth_set_power(state: i32) {
    if let Some(addr) = crate::frameworks::sys::bluetooth::resolve("IOBluetoothPreferenceSetControllerPowerState") {
        let f: unsafe extern "C" fn(i32) -> i32 = unsafe { std::mem::transmute(addr) };
        let _ = unsafe { f(state) };
    }
}

// ------------------------------------------------------------------ IOHID over Linux /sys/class/hidraw & /dev/hidraw*

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HidElemDesc {
    pub elem_type: i32,
    pub usage_page: u32,
    pub usage: u32,
    pub report_id: u32,
    pub report_size: u32,
    pub logical_min: i64,
    pub logical_max: i64,
    pub parent: Option<usize>,
}

#[derive(Clone, Copy, Default)]
struct HidGlobal {
    usage_page: u32,
    logical_min: i64,
    logical_max: i64,
    report_size: u32,
    report_id: u32,
    report_count: u32,
}

fn hid_item_u32(bytes: &[u8]) -> u32 {
    match bytes.len() {
        0 => 0,
        1 => bytes[0] as u32,
        2 => u16::from_le_bytes([bytes[0], bytes[1]]) as u32,
        _ => u32::from_le_bytes([bytes[0], bytes[1], bytes.get(2).copied().unwrap_or(0), bytes.get(3).copied().unwrap_or(0)]),
    }
}

fn hid_item_i64(bytes: &[u8]) -> i64 {
    match bytes.len() {
        0 => 0,
        1 => (bytes[0] as i8) as i64,
        2 => i16::from_le_bytes([bytes[0], bytes[1]]) as i64,
        _ => i32::from_le_bytes([bytes[0], bytes[1], bytes.get(2).copied().unwrap_or(0), bytes.get(3).copied().unwrap_or(0)]) as i64,
    }
}

/// Parses a USB/I2C/Bluetooth HID 1.11 Report Descriptor into `(primary_usage_page, primary_usage, elements)`.
pub fn parse_hid_report_descriptor(desc: &[u8]) -> (u32, u32, Vec<HidElemDesc>) {
    let mut g = HidGlobal::default();
    let mut g_stack: Vec<HidGlobal> = Vec::new();
    let mut usages: Vec<u32> = Vec::new();
    let mut usage_min: Option<u32> = None;
    let mut usage_max: Option<u32> = None;
    let mut coll_stack: Vec<usize> = Vec::new();
    let mut elems: Vec<HidElemDesc> = Vec::new();
    let mut primary = (0u32, 0u32);

    let mut i = 0usize;
    while i < desc.len() {
        let prefix = desc[i];
        i += 1;
        if prefix == 0xFE {
            if i + 2 > desc.len() {
                break;
            }
            let dlen = desc[i] as usize;
            i = (i + 2 + dlen).min(desc.len());
            continue;
        }
        let dlen = match prefix & 0x03 {
            0 => 0,
            1 => 1,
            2 => 2,
            _ => 4,
        };
        if i + dlen > desc.len() {
            break;
        }
        let payload = &desc[i..i + dlen];
        i += dlen;
        let b_type = (prefix >> 2) & 0x03;
        let b_tag = (prefix >> 4) & 0x0F;

        match (b_type, b_tag) {
            // Global items
            (1, 0x0) => g.usage_page = hid_item_u32(payload),
            (1, 0x1) => g.logical_min = hid_item_i64(payload),
            (1, 0x2) => g.logical_max = hid_item_i64(payload),
            (1, 0x7) => g.report_size = hid_item_u32(payload),
            (1, 0x8) => g.report_id = hid_item_u32(payload),
            (1, 0x9) => g.report_count = hid_item_u32(payload),
            (1, 0xA) => g_stack.push(g),
            (1, 0xB) => {
                if let Some(prev) = g_stack.pop() {
                    g = prev;
                }
            }
            // Local items
            (2, 0x0) => usages.push(hid_item_u32(payload)),
            (2, 0x1) => usage_min = Some(hid_item_u32(payload)),
            (2, 0x2) => usage_max = Some(hid_item_u32(payload)),
            // Main items
            (0, 0xA) => {
                let u = usages.first().copied().or(usage_min).unwrap_or(0);
                if coll_stack.is_empty() && primary == (0, 0) && (g.usage_page != 0 || u != 0) {
                    primary = (g.usage_page, u);
                }
                let idx = elems.len();
                elems.push(HidElemDesc {
                    elem_type: 513, // kIOHIDElementTypeCollection
                    usage_page: g.usage_page,
                    usage: u,
                    report_id: g.report_id,
                    report_size: 0,
                    logical_min: 0,
                    logical_max: 0,
                    parent: coll_stack.last().copied(),
                });
                coll_stack.push(idx);
                usages.clear();
                usage_min = None;
                usage_max = None;
            }
            (0, 0xC) => {
                let _ = coll_stack.pop();
                usages.clear();
                usage_min = None;
                usage_max = None;
            }
            (0, tag @ (0x8 | 0x9 | 0xB)) => {
                let flags = hid_item_u32(payload);
                let is_const = flags & 0x01 != 0;
                let count = g.report_count.min(512);
                if !is_const || !usages.is_empty() || usage_min.is_some() {
                    for idx in 0..count {
                        let u = if !usages.is_empty() {
                            usages.get(idx as usize).copied().unwrap_or_else(|| *usages.last().unwrap())
                        } else if let Some(umin) = usage_min {
                            let umax = usage_max.unwrap_or(umin);
                            (umin + idx).min(umax)
                        } else {
                            0
                        };
                        let is_var = flags & 0x02 != 0;
                        let is_rel = flags & 0x04 != 0;
                        let elem_type = match tag {
                            0x8 => {
                                if g.usage_page == 0x09 || (is_var && g.report_size == 1) {
                                    2 // kIOHIDElementTypeInput_Button
                                } else if is_var && (is_rel || (g.usage_page == 0x01 && (0x30..=0x38).contains(&u))) {
                                    3 // kIOHIDElementTypeInput_Axis
                                } else if !is_var && g.usage_page == 0x07 {
                                    4 // kIOHIDElementTypeInput_ScanCodes
                                } else {
                                    1 // kIOHIDElementTypeInput_Misc
                                }
                            }
                            0x9 => 129, // kIOHIDElementTypeOutput
                            _ => 257,   // kIOHIDElementTypeFeature
                        };
                        elems.push(HidElemDesc {
                            elem_type,
                            usage_page: g.usage_page,
                            usage: u,
                            report_id: g.report_id,
                            report_size: g.report_size,
                            logical_min: g.logical_min,
                            logical_max: g.logical_max,
                            parent: coll_stack.last().copied(),
                        });
                    }
                }
                usages.clear();
                usage_min = None;
                usage_max = None;
            }
            _ => {}
        }
    }
    (primary.0, primary.1, elems)
}

#[derive(Clone)]
struct HidRawInfo {
    index: u32,
    service_id: u32,
    dev_node: String,
    transport: String,
    vendor_id: i64,
    product_id: i64,
    product: String,
    serial: String,
    phys: String,
    primary_usage_page: u32,
    primary_usage: u32,
    descriptor: Vec<u8>,
    elements: Vec<HidElemDesc>,
}

fn discover_hidraw() -> Vec<HidRawInfo> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir("/sys/class/hidraw") else { return out };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let fname = entry.file_name().to_string_lossy().into_owned();
        let Some(num_s) = fname.strip_prefix("hidraw") else { continue };
        let Ok(index) = num_s.parse::<u32>() else { continue };
        let dev_dir = entry.path().join("device");
        let uevent = std::fs::read_to_string(dev_dir.join("uevent")).unwrap_or_default();
        let mut bus = 0u16;
        let mut vendor_id = 0i64;
        let mut product_id = 0i64;
        let mut product = fname.clone();
        let mut serial = String::new();
        let mut phys = String::new();
        for line in uevent.lines() {
            if let Some(rest) = line.strip_prefix("HID_ID=") {
                let mut parts = rest.split(':');
                bus = parts.next().and_then(|s| u16::from_str_radix(s, 16).ok()).unwrap_or(0);
                vendor_id = parts.next().and_then(|s| i64::from_str_radix(s, 16).ok()).unwrap_or(0);
                product_id = parts.next().and_then(|s| i64::from_str_radix(s, 16).ok()).unwrap_or(0);
            } else if let Some(rest) = line.strip_prefix("HID_NAME=") {
                if !rest.trim().is_empty() {
                    product = rest.trim().to_string();
                }
            } else if let Some(rest) = line.strip_prefix("HID_UNIQ=") {
                serial = rest.trim().to_string();
            } else if let Some(rest) = line.strip_prefix("HID_PHYS=") {
                phys = rest.trim().to_string();
            }
        }
        let transport = match bus {
            0x03 => "USB",
            0x05 => "Bluetooth",
            0x18 => "I2C",
            0x1C => "SPI",
            0x1F => "ISHTP",
            _ => "HID",
        }
        .to_string();
        let descriptor = std::fs::read(dev_dir.join("report_descriptor")).unwrap_or_default();
        let (primary_usage_page, primary_usage, elements) = parse_hid_report_descriptor(&descriptor);
        out.push(HidRawInfo {
            index,
            service_id: 100 + index,
            dev_node: format!("/dev/hidraw{index}"),
            transport,
            vendor_id,
            product_id,
            product,
            serial,
            phys,
            primary_usage_page,
            primary_usage,
            descriptor,
            elements,
        });
    }
    out
}

fn hidraw_services() -> Vec<Svc> {
    discover_hidraw()
        .into_iter()
        .map(|h| Svc {
            id: h.service_id,
            class_name: "IOHIDDevice".into(),
            name: format!("hidraw{}", h.index),
            parent: 2,
            props: vec![
                ("Transport".into(), Prop::S(h.transport)),
                ("VendorID".into(), Prop::N(h.vendor_id)),
                ("ProductID".into(), Prop::N(h.product_id)),
                ("Product".into(), Prop::S(h.product)),
                ("SerialNumber".into(), Prop::S(h.serial)),
                ("PrimaryUsagePage".into(), Prop::N(h.primary_usage_page as i64)),
                ("PrimaryUsage".into(), Prop::N(h.primary_usage as i64)),
                ("ReportDescriptor".into(), Prop::D(h.descriptor)),
            ],
        })
        .collect()
}

struct HidDeviceObj {
    info: HidRawInfo,
    fd: Mutex<i32>,
    report_cb: Mutex<Option<(usize, usize)>>,
}

struct HidElementObj {
    dev: CFTypeRef,
    parent: CFTypeRef,
    desc: HidElemDesc,
}
unsafe impl Send for HidElementObj {}
unsafe impl Sync for HidElementObj {}

struct HidValueObj {
    elem: CFTypeRef,
    bytes: Vec<u8>,
}
unsafe impl Send for HidValueObj {}
unsafe impl Sync for HidValueObj {}

struct HidManagerObj {
    matchers: Vec<Vec<(String, i64, String)>>, // list of matching dicts: (key, num, str)
    has_filter: bool,
    match_cb: Option<(usize, usize)>,
    remove_cb: Option<(usize, usize)>,
    input_cb: Option<(usize, usize)>,
}

unsafe fn drop_hid_mgr(p: CFTypeRef) {
    let _ = unsafe { Box::from_raw(p as *mut ExtObj<Mutex<HidManagerObj>>) };
}

fn hid_ptr_eq(a: CFTypeRef, b: CFTypeRef) -> bool {
    a == b
}
fn hid_ptr_hash(p: CFTypeRef) -> u64 {
    p as usize as u64
}

fn hid_dev_tid() -> u16 {
    cg_type_id!(SLOT_HID_DEVICE, hid_dev_destroy, hid_dev_eq, hid_ptr_hash, hid_dev_desc)
}
fn hid_dev_destroy(p: CFTypeRef) {
    extern "C" {
        fn close(fd: c_int) -> c_int;
    }
    if let Some(d) = cgobj::body::<HidDeviceObj>(p, hid_dev_tid()) {
        let mut fd = d.fd.lock().unwrap_or_else(|e| e.into_inner());
        if *fd >= 0 {
            unsafe { close(*fd) };
            *fd = -1;
        }
    }
    cgobj::free::<HidDeviceObj>(p);
}
fn hid_dev_eq(a: CFTypeRef, b: CFTypeRef) -> bool {
    match (cgobj::body::<HidDeviceObj>(a, hid_dev_tid()), cgobj::body::<HidDeviceObj>(b, hid_dev_tid())) {
        (Some(x), Some(y)) => x.info.dev_node == y.info.dev_node,
        _ => false,
    }
}
fn hid_dev_desc(p: CFTypeRef) -> String {
    cgobj::body::<HidDeviceObj>(p, hid_dev_tid())
        .map(|d| format!("<IOHIDDevice {} {:04x}:{:04x}>", d.info.dev_node, d.info.vendor_id, d.info.product_id))
        .unwrap_or_else(|| "<IOHIDDevice>".into())
}

fn hid_elem_tid() -> u16 {
    cg_type_id!(SLOT_HID_ELEMENT, hid_elem_destroy, hid_ptr_eq, hid_ptr_hash, hid_elem_desc)
}
fn hid_elem_destroy(p: CFTypeRef) {
    if let Some(e) = cgobj::body::<HidElementObj>(p, hid_elem_tid()) {
        if !e.dev.is_null() {
            cf::drop_cf(e.dev);
        }
        if !e.parent.is_null() {
            cf::drop_cf(e.parent);
        }
    }
    cgobj::free::<HidElementObj>(p);
}
fn hid_elem_desc(p: CFTypeRef) -> String {
    cgobj::body::<HidElementObj>(p, hid_elem_tid())
        .map(|e| format!("<IOHIDElement page={:#x} usage={:#x}>", e.desc.usage_page, e.desc.usage))
        .unwrap_or_else(|| "<IOHIDElement>".into())
}

fn hid_val_tid() -> u16 {
    cg_type_id!(SLOT_HID_VALUE, hid_val_destroy, hid_ptr_eq, hid_ptr_hash, hid_val_desc)
}
fn hid_val_destroy(p: CFTypeRef) {
    if let Some(v) = cgobj::body::<HidValueObj>(p, hid_val_tid()) {
        if !v.elem.is_null() {
            cf::drop_cf(v.elem);
        }
    }
    cgobj::free::<HidValueObj>(p);
}
fn hid_val_desc(_p: CFTypeRef) -> String {
    "<IOHIDValue>".into()
}

fn make_hid_device(info: HidRawInfo) -> CFTypeRef {
    cgobj::adopt(
        hid_dev_tid(),
        HidDeviceObj {
            info,
            fd: Mutex::new(-1),
            report_cb: Mutex::new(None),
        },
    )
}

fn parse_match_dict(d: CFTypeRef) -> Vec<(String, i64, String)> {
    let mut rules = Vec::new();
    if d.is_null() {
        return rules;
    }
    for (k, v) in cf::dict_items(d) {
        if let Some(ks) = cf::str_get(k) {
            if let Some(n) = cf::as_i64(v) {
                rules.push((ks, n, String::new()));
            } else if let Some(s) = cf::str_get(v) {
                rules.push((ks, 0, s));
            }
        }
    }
    rules
}

fn hid_info_matches(h: &HidRawInfo, rules: &[(String, i64, String)]) -> bool {
    for (k, n, s) in rules {
        let ok = match k.as_str() {
            "VendorID" => h.vendor_id == *n,
            "ProductID" => h.product_id == *n,
            "DeviceUsagePage" | "PrimaryUsagePage" => {
                h.primary_usage_page as i64 == *n || h.elements.iter().any(|e| e.usage_page as i64 == *n)
            }
            "DeviceUsage" | "PrimaryUsage" => {
                h.primary_usage as i64 == *n || h.elements.iter().any(|e| e.usage as i64 == *n)
            }
            "Transport" => h.transport.eq_ignore_ascii_case(s),
            "Product" => h.product == *s,
            "SerialNumber" => h.serial == *s,
            _ => true,
        };
        if !ok {
            return false;
        }
    }
    true
}

fn manager_filtered_devices(m: CFTypeRef) -> Vec<CFTypeRef> {
    let Some(lock) = external::borrow::<Mutex<HidManagerObj>>(m, TID_HID) else { return Vec::new() };
    let st = lock.lock().unwrap_or_else(|e| e.into_inner());
    let all = discover_hidraw();
    let mut devs = Vec::new();
    for h in all {
        let keep = if !st.has_filter {
            true
        } else if st.matchers.is_empty() {
            true
        } else {
            st.matchers.iter().any(|r| hid_info_matches(&h, r))
        };
        if keep {
            devs.push(make_hid_device(h));
        }
    }
    devs
}

unsafe extern "C" fn hid_manager_create(_a: CFTypeRef, _opts: u32) -> CFTypeRef {
    external::alloc(
        TID_HID,
        &HID_VT,
        Mutex::new(HidManagerObj {
            matchers: Vec::new(),
            has_filter: false,
            match_cb: None,
            remove_cb: None,
            input_cb: None,
        }),
    )
}
unsafe extern "C" fn hid_manager_type() -> usize {
    TID_HID as usize
}
unsafe extern "C" fn hid_device_type() -> usize {
    hid_dev_tid() as usize
}
unsafe extern "C" fn hid_element_type() -> usize {
    hid_elem_tid() as usize
}
unsafe extern "C" fn hid_value_type() -> usize {
    hid_val_tid() as usize
}
unsafe extern "C" fn hid_manager_open(m: CFTypeRef, _opts: u32) -> i32 {
    let cb = external::borrow::<Mutex<HidManagerObj>>(m, TID_HID)
        .and_then(|l| l.lock().unwrap_or_else(|e| e.into_inner()).match_cb);
    if let Some((fn_ptr, ctx)) = cb {
        if fn_ptr != 0 {
            let devs = manager_filtered_devices(m);
            type MatchCb = unsafe extern "C" fn(usize, i32, CFTypeRef, CFTypeRef);
            let f: MatchCb = unsafe { std::mem::transmute(fn_ptr) };
            for d in devs {
                unsafe { f(ctx, 0, m, d) };
                cf::drop_cf(d);
            }
        }
    }
    0
}
unsafe extern "C" fn hid_manager_close(_m: CFTypeRef, _opts: u32) -> i32 {
    0
}
unsafe extern "C" fn hid_manager_set_matching(m: CFTypeRef, d: CFTypeRef) {
    let Some(lock) = external::borrow::<Mutex<HidManagerObj>>(m, TID_HID) else { return };
    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
    st.matchers.clear();
    if d.is_null() {
        st.has_filter = false;
    } else {
        st.has_filter = true;
        st.matchers.push(parse_match_dict(d));
    }
}
unsafe extern "C" fn hid_manager_set_multiple(m: CFTypeRef, a: CFTypeRef) {
    let Some(lock) = external::borrow::<Mutex<HidManagerObj>>(m, TID_HID) else { return };
    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
    st.matchers.clear();
    if a.is_null() {
        st.has_filter = false;
    } else {
        st.has_filter = true;
        for d in cf::array_get(a).unwrap_or_default() {
            st.matchers.push(parse_match_dict(d));
        }
    }
}
unsafe extern "C" fn hid_manager_sched(_m: CFTypeRef, _rl: CFTypeRef, _mode: CFTypeRef) {}
unsafe extern "C" fn hid_manager_unsched(_m: CFTypeRef, _rl: CFTypeRef, _mode: CFTypeRef) {}
unsafe extern "C" fn hid_manager_reg_match(m: CFTypeRef, cb: *const u8, ctx: *mut u8) {
    if let Some(lock) = external::borrow::<Mutex<HidManagerObj>>(m, TID_HID) {
        lock.lock().unwrap_or_else(|e| e.into_inner()).match_cb = (!cb.is_null()).then_some((cb as usize, ctx as usize));
    }
}
unsafe extern "C" fn hid_manager_reg_remove(m: CFTypeRef, cb: *const u8, ctx: *mut u8) {
    if let Some(lock) = external::borrow::<Mutex<HidManagerObj>>(m, TID_HID) {
        lock.lock().unwrap_or_else(|e| e.into_inner()).remove_cb = (!cb.is_null()).then_some((cb as usize, ctx as usize));
    }
}
unsafe extern "C" fn hid_manager_reg_input(m: CFTypeRef, cb: *const u8, ctx: *mut u8) {
    if let Some(lock) = external::borrow::<Mutex<HidManagerObj>>(m, TID_HID) {
        lock.lock().unwrap_or_else(|e| e.into_inner()).input_cb = (!cb.is_null()).then_some((cb as usize, ctx as usize));
    }
}
unsafe extern "C" fn hid_manager_devices(m: CFTypeRef) -> CFTypeRef {
    let devs = manager_filtered_devices(m);
    if devs.is_empty() {
        return cf::set_empty();
    }
    let set = cf_bridge::set_new(&devs, false);
    for d in devs {
        cf::drop_cf(d);
    }
    set
}
unsafe extern "C" fn hid_check_access(_req: u32) -> i32 {
    // 0 = kIOHIDAccessTypeGranted if at least one hidraw node is readable, else 1 = Denied.
    let any_readable = discover_hidraw().iter().any(|h| std::fs::File::open(&h.dev_node).is_ok());
    if any_readable || !Path::new("/dev/hidraw0").exists() { 0 } else { 1 }
}
unsafe extern "C" fn hid_device_create(_a: CFTypeRef, svc: u32) -> CFTypeRef {
    discover_hidraw()
        .into_iter()
        .find(|h| h.service_id == svc)
        .map(make_hid_device)
        .unwrap_or(std::ptr::null())
}
unsafe extern "C" fn hid_device_open(d: CFTypeRef, _opts: u32) -> i32 {
    extern "C" {
        fn open(path: *const c_char, flags: c_int, ...) -> c_int;
        fn __errno_location() -> *mut c_int;
    }
    let Some(dev) = cgobj::body::<HidDeviceObj>(d, hid_dev_tid()) else { return BAD_ARG };
    let mut fd_g = dev.fd.lock().unwrap_or_else(|e| e.into_inner());
    if *fd_g >= 0 {
        return 0;
    }
    let Ok(cpath) = CString::new(dev.info.dev_node.as_str()) else { return BAD_ARG };
    // O_RDWR | O_NONBLOCK | O_CLOEXEC = 0x2 | 0x800 | 0x80000
    let mut fd = unsafe { open(cpath.as_ptr(), 0x80802) };
    if fd < 0 {
        // Fallback to O_RDONLY | O_NONBLOCK | O_CLOEXEC
        fd = unsafe { open(cpath.as_ptr(), 0x80800) };
    }
    if fd < 0 {
        let err = unsafe { *__errno_location() };
        return if err == 1 || err == 13 { NOT_PERMITTED } else { NO_DEVICE };
    }
    *fd_g = fd;
    0
}
unsafe extern "C" fn hid_device_close(d: CFTypeRef, _opts: u32) -> i32 {
    extern "C" {
        fn close(fd: c_int) -> c_int;
    }
    let Some(dev) = cgobj::body::<HidDeviceObj>(d, hid_dev_tid()) else { return BAD_ARG };
    let mut fd_g = dev.fd.lock().unwrap_or_else(|e| e.into_inner());
    if *fd_g >= 0 {
        unsafe { close(*fd_g) };
        *fd_g = -1;
    }
    0
}
unsafe extern "C" fn hid_device_prop(d: CFTypeRef, k: CFTypeRef) -> CFTypeRef {
    let Some(dev) = cgobj::body::<HidDeviceObj>(d, hid_dev_tid()) else { return std::ptr::null() };
    let Some(key) = cf::str_get(k) else { return std::ptr::null() };
    let h = &dev.info;
    // Note: IOHIDDeviceGetProperty follows the Get Rule; leak/cache or autorelease? On CF types without an
    // ObjC pool, properties are small values; keep them alive via cf_bridge or return +1? Wait: let's return
    // cached values or standard CF objects. Returning CF objects from `property(h.service_id, &key)` matches
    // the rest of IOKit.
    match key.as_str() {
        "Transport" => cf::str_new(&h.transport),
        "VendorID" => cf::num_i64(h.vendor_id),
        "ProductID" => cf::num_i64(h.product_id),
        "Product" => cf::str_new(&h.product),
        "SerialNumber" => cf::str_new(&h.serial),
        "PhysicalDeviceUniqueID" => cf::str_new(&h.phys),
        "LocationID" => cf::num_i64((0x1400_0000u32 | h.index) as i64),
        "PrimaryUsagePage" => cf::num_i64(h.primary_usage_page as i64),
        "PrimaryUsage" => cf::num_i64(h.primary_usage as i64),
        "ReportDescriptor" => cf::data_new(&h.descriptor),
        _ => std::ptr::null(),
    }
}
unsafe extern "C" fn hid_device_service(d: CFTypeRef) -> u32 {
    cgobj::body::<HidDeviceObj>(d, hid_dev_tid()).map(|x| x.info.service_id).unwrap_or(0)
}
unsafe extern "C" fn hid_device_elements(d: CFTypeRef, matching: CFTypeRef) -> CFTypeRef {
    let Some(dev) = cgobj::body::<HidDeviceObj>(d, hid_dev_tid()) else { return std::ptr::null() };
    let rules = parse_match_dict(matching);
    let mut built: Vec<CFTypeRef> = Vec::with_capacity(dev.info.elements.len());
    for desc in &dev.info.elements {
        let parent = desc
            .parent
            .and_then(|idx| built.get(idx).copied())
            .map(cf::keep)
            .unwrap_or(std::ptr::null());
        let obj = cgobj::adopt(
            hid_elem_tid(),
            HidElementObj {
                dev: cf::keep(d),
                parent,
                desc: desc.clone(),
            },
        );
        built.push(obj);
    }
    let mut filtered = Vec::new();
    for (idx, desc) in dev.info.elements.iter().enumerate() {
        let ok = rules.iter().all(|(k, n, _)| match k.as_str() {
            "UsagePage" => desc.usage_page as i64 == *n,
            "Usage" => desc.usage as i64 == *n,
            "Type" => desc.elem_type as i64 == *n,
            "ReportID" => desc.report_id as i64 == *n,
            _ => true,
        });
        if ok {
            filtered.push(built[idx]);
        }
    }
    let arr = cf::array_new(&filtered);
    for obj in built {
        cf::drop_cf(obj);
    }
    arr
}
unsafe extern "C" fn hid_device_sched(_d: CFTypeRef, _rl: CFTypeRef, _mode: CFTypeRef) {}
unsafe extern "C" fn hid_device_unsched(_d: CFTypeRef, _rl: CFTypeRef, _mode: CFTypeRef) {}
unsafe extern "C" fn hid_device_reg_report(d: CFTypeRef, _buf: *mut u8, _len: i64, cb: *const u8, ctx: *mut u8) {
    if let Some(dev) = cgobj::body::<HidDeviceObj>(d, hid_dev_tid()) {
        *dev.report_cb.lock().unwrap_or_else(|e| e.into_inner()) = (!cb.is_null()).then_some((cb as usize, ctx as usize));
    }
}

const fn hid_ioc_rw(nr: u8, len: usize) -> c_ulong {
    let sz = (len & 0x3fff) as c_ulong;
    (3u64 << 30) | (sz << 16) | ((b'H' as u64) << 8) | (nr as u64)
}

unsafe extern "C" fn hid_device_get_report(d: CFTypeRef, report_type: i32, report_id: i64, buf: *mut u8, p_len: *mut i64) -> i32 {
    extern "C" {
        fn ioctl(fd: c_int, req: c_ulong, ...) -> c_int;
        fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    }
    if buf.is_null() || p_len.is_null() {
        return BAD_ARG;
    }
    let cap = unsafe { *p_len };
    if cap <= 0 || cap > 16384 {
        return BAD_ARG;
    }
    let Some(dev) = cgobj::body::<HidDeviceObj>(d, hid_dev_tid()) else { return BAD_ARG };
    let fd = *dev.fd.lock().unwrap_or_else(|e| e.into_inner());
    if fd < 0 {
        return NOT_OPEN;
    }
    let len = cap as usize;
    unsafe { *buf = report_id as u8 };
    // kIOHIDReportTypeInput = 0, Output = 1, Feature = 2
    let got = if report_type == 2 {
        unsafe { ioctl(fd, hid_ioc_rw(0x07, len), buf) as isize } // HIDIOCGFEATURE
    } else if report_type == 0 {
        let r = unsafe { ioctl(fd, hid_ioc_rw(0x0A, len), buf) as isize }; // HIDIOCGINPUT
        if r >= 0 { r } else { unsafe { read(fd, buf as *mut c_void, len) } }
    } else {
        return BAD_ARG;
    };
    if got < 0 {
        return IO_ERR;
    }
    unsafe { *p_len = got as i64 };
    0
}

unsafe extern "C" fn hid_device_set_report(d: CFTypeRef, report_type: i32, report_id: i64, buf: *const u8, len: i64) -> i32 {
    extern "C" {
        fn ioctl(fd: c_int, req: c_ulong, ...) -> c_int;
        fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    }
    if buf.is_null() || len <= 0 || len > 16384 {
        return BAD_ARG;
    }
    let Some(dev) = cgobj::body::<HidDeviceObj>(d, hid_dev_tid()) else { return BAD_ARG };
    let fd = *dev.fd.lock().unwrap_or_else(|e| e.into_inner());
    if fd < 0 {
        return NOT_OPEN;
    }
    let raw = unsafe { std::slice::from_raw_parts(buf, len as usize) };
    let mut pkt = Vec::with_capacity(raw.len() + 1);
    if report_id > 0 && raw.first().copied() != Some(report_id as u8) {
        pkt.push(report_id as u8);
    }
    pkt.extend_from_slice(raw);
    let rc = if report_type == 2 {
        unsafe { ioctl(fd, hid_ioc_rw(0x06, pkt.len()), pkt.as_mut_ptr()) as isize } // HIDIOCSFEATURE
    } else {
        unsafe { write(fd, pkt.as_ptr() as *const c_void, pkt.len()) }
    };
    if rc < 0 { IO_ERR } else { 0 }
}

unsafe extern "C" fn hid_elem_logical_max(e: CFTypeRef) -> i64 {
    cgobj::body::<HidElementObj>(e, hid_elem_tid()).map(|x| x.desc.logical_max).unwrap_or(0)
}
unsafe extern "C" fn hid_elem_logical_min(e: CFTypeRef) -> i64 {
    cgobj::body::<HidElementObj>(e, hid_elem_tid()).map(|x| x.desc.logical_min).unwrap_or(0)
}
unsafe extern "C" fn hid_elem_report_id(e: CFTypeRef) -> u32 {
    cgobj::body::<HidElementObj>(e, hid_elem_tid()).map(|x| x.desc.report_id).unwrap_or(0)
}
unsafe extern "C" fn hid_elem_report_size(e: CFTypeRef) -> u32 {
    cgobj::body::<HidElementObj>(e, hid_elem_tid()).map(|x| x.desc.report_size).unwrap_or(0)
}
unsafe extern "C" fn hid_elem_type(e: CFTypeRef) -> i32 {
    cgobj::body::<HidElementObj>(e, hid_elem_tid()).map(|x| x.desc.elem_type).unwrap_or(0)
}
unsafe extern "C" fn hid_elem_usage(e: CFTypeRef) -> u32 {
    cgobj::body::<HidElementObj>(e, hid_elem_tid()).map(|x| x.desc.usage).unwrap_or(0)
}
unsafe extern "C" fn hid_elem_usage_page(e: CFTypeRef) -> u32 {
    cgobj::body::<HidElementObj>(e, hid_elem_tid()).map(|x| x.desc.usage_page).unwrap_or(0)
}
unsafe extern "C" fn hid_element_parent(e: CFTypeRef) -> CFTypeRef {
    cgobj::body::<HidElementObj>(e, hid_elem_tid()).map(|x| x.parent).unwrap_or(std::ptr::null())
}
unsafe extern "C" fn hid_element_device(e: CFTypeRef) -> CFTypeRef {
    cgobj::body::<HidElementObj>(e, hid_elem_tid()).map(|x| x.dev).unwrap_or(std::ptr::null())
}

unsafe extern "C" fn hid_value_create_with_int(_a: CFTypeRef, elem: CFTypeRef, _ts: u64, value: i64) -> CFTypeRef {
    let elem = if elem.is_null() { std::ptr::null() } else { cf::keep(elem) };
    cgobj::adopt(
        hid_val_tid(),
        HidValueObj {
            elem,
            bytes: value.to_le_bytes().to_vec(),
        },
    )
}
unsafe extern "C" fn hid_value_create_with_bytes(_a: CFTypeRef, elem: CFTypeRef, _ts: u64, bytes: *const u8, len: i64) -> CFTypeRef {
    if bytes.is_null() || len < 0 || len > 16384 {
        return std::ptr::null();
    }
    let slice = if len == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(bytes, len as usize) } };
    let elem = if elem.is_null() { std::ptr::null() } else { cf::keep(elem) };
    cgobj::adopt(
        hid_val_tid(),
        HidValueObj {
            elem,
            bytes: slice.to_vec(),
        },
    )
}
unsafe extern "C" fn hid_value_int(v: CFTypeRef) -> i64 {
    let Some(val) = cgobj::body::<HidValueObj>(v, hid_val_tid()) else { return 0 };
    let mut b = [0u8; 8];
    let n = val.bytes.len().min(8);
    b[..n].copy_from_slice(&val.bytes[..n]);
    i64::from_le_bytes(b)
}
unsafe extern "C" fn hid_value_element(v: CFTypeRef) -> CFTypeRef {
    cgobj::body::<HidValueObj>(v, hid_val_tid()).map(|x| x.elem).unwrap_or(std::ptr::null())
}
unsafe extern "C" fn hid_value_bytes(v: CFTypeRef) -> *const u8 {
    cgobj::body::<HidValueObj>(v, hid_val_tid()).map(|x| x.bytes.as_ptr()).unwrap_or(std::ptr::null())
}
unsafe extern "C" fn hid_value_len(v: CFTypeRef) -> i64 {
    cgobj::body::<HidValueObj>(v, hid_val_tid()).map(|x| x.bytes.len() as i64).unwrap_or(0)
}

unsafe extern "C" fn io_reg_get_child_iter(_entry: u32, _plane: *const c_char, iter: *mut u32) -> i32 {
    if iter.is_null() { return BAD_ARG; }
    unsafe { *iter = new_iter(Vec::new()) };
    0
}
unsafe extern "C" fn io_reg_get_path(entry: u32, _plane: *const c_char, path: *mut c_char) -> i32 {
    if path.is_null() { return BAD_ARG; }
    let s = format!("IOService:/entry-{entry}");
    let b = s.as_bytes();
    let n = b.len().min(511);
    unsafe {
        std::ptr::copy_nonoverlapping(b.as_ptr(), path as *mut u8, n);
        *(path as *mut u8).add(n) = 0;
    }
    0
}
unsafe extern "C" fn io_service_wait_quiet(_svc: u32, _wait: *const c_void) -> i32 { 0 }
unsafe extern "C" fn io_service_open(_svc: u32, _task: u32, _ty: u32, connect: *mut u32) -> i32 {
    if !connect.is_null() {
        unsafe { *connect = 0 };
    }
    UNSUPPORTED
}
unsafe extern "C" fn io_connect_call_method(
    _conn: u32,
    _sel: u32,
    _in_scalars: *const u64,
    _in_cnt: u32,
    _in_struct: *const c_void,
    _in_struct_cnt: usize,
    _out_scalars: *mut u64,
    out_cnt: *mut u32,
    _out_struct: *mut c_void,
    out_struct_cnt: *mut usize,
) -> i32 {
    if !out_cnt.is_null() {
        unsafe { *out_cnt = 0 };
    }
    if !out_struct_cnt.is_null() {
        unsafe { *out_struct_cnt = 0 };
    }
    UNSUPPORTED
}
unsafe extern "C" fn io_connect_call_struct_method(
    _conn: u32,
    _sel: u32,
    _in_struct: *const c_void,
    _in_struct_cnt: usize,
    _out_struct: *mut c_void,
    out_struct_cnt: *mut usize,
) -> i32 {
    if !out_struct_cnt.is_null() {
        unsafe { *out_struct_cnt = 0 };
    }
    UNSUPPORTED
}
unsafe extern "C" fn io_connect_call_scalar_method(
    _conn: u32,
    _sel: u32,
    _in_scalars: *const u64,
    _in_cnt: u32,
    _out_scalars: *mut u64,
    out_cnt: *mut u32,
) -> i32 {
    if !out_cnt.is_null() {
        unsafe { *out_cnt = 0 };
    }
    UNSUPPORTED
}
unsafe extern "C" fn io_connect_call_async_method(
    _conn: u32,
    _sel: u32,
    _wake_port: u32,
    _ref_: *mut u64,
    _ref_cnt: u32,
    _in_scalars: *const u64,
    _in_cnt: u32,
    _in_struct: *const c_void,
    _in_struct_cnt: usize,
    _out_scalars: *mut u64,
    out_cnt: *mut u32,
    _out_struct: *mut c_void,
    out_struct_cnt: *mut usize,
) -> i32 {
    if !out_cnt.is_null() {
        unsafe { *out_cnt = 0 };
    }
    if !out_struct_cnt.is_null() {
        unsafe { *out_struct_cnt = 0 };
    }
    UNSUPPORTED
}
unsafe extern "C" fn io_connect_call_async_struct_method(
    _conn: u32,
    _sel: u32,
    _wake_port: u32,
    _ref_: *mut u64,
    _ref_cnt: u32,
    _in_struct: *const c_void,
    _in_struct_cnt: usize,
    _out_struct: *mut c_void,
    out_struct_cnt: *mut usize,
) -> i32 {
    if !out_struct_cnt.is_null() {
        unsafe { *out_struct_cnt = 0 };
    }
    UNSUPPORTED
}
unsafe extern "C" fn io_connect_call_async_scalar_method(
    _conn: u32,
    _sel: u32,
    _wake_port: u32,
    _ref_: *mut u64,
    _ref_cnt: u32,
    _in_scalars: *const u64,
    _in_cnt: u32,
    _out_scalars: *mut u64,
    out_cnt: *mut u32,
) -> i32 {
    if !out_cnt.is_null() {
        unsafe { *out_cnt = 0 };
    }
    UNSUPPORTED
}
unsafe extern "C" fn io_connect_set_cf_prop(_conn: u32, _key: CFTypeRef, _val: CFTypeRef) -> i32 { UNSUPPORTED }
unsafe extern "C" fn io_connect_set_cf_props(_conn: u32, _props: CFTypeRef) -> i32 { UNSUPPORTED }
unsafe extern "C" fn io_connect_map_memory(_conn: u32, _ty: u32, _task: u32, addr: *mut u64, size: *mut u64, _opts: u32) -> i32 {
    if !addr.is_null() { unsafe { *addr = 0 }; }
    if !size.is_null() { unsafe { *size = 0 }; }
    UNSUPPORTED
}
unsafe extern "C" fn io_connect_unmap_memory(_conn: u32, _ty: u32, _task: u32, _addr: u64) -> i32 { UNSUPPORTED }
unsafe extern "C" fn hid_device_get_value(_dev: CFTypeRef, _el: CFTypeRef, out: *mut CFTypeRef) -> i32 {
    if !out.is_null() { unsafe { *out = std::ptr::null() }; }
    BAD_ARG
}
unsafe extern "C" fn hid_device_reg_input_val(_dev: CFTypeRef, _cb: usize, _ctx: *mut c_void) {}
unsafe extern "C" fn hid_device_set_val_mult(_dev: CFTypeRef, _mult: CFTypeRef) -> i32 { 0 }
unsafe extern "C" fn hid_elem_zero_u32(_el: CFTypeRef) -> u32 { 0 }
unsafe extern "C" fn hid_elem_zero_i64(_el: CFTypeRef) -> i64 { 0 }
unsafe extern "C" fn hid_elem_one_u32(_el: CFTypeRef) -> u32 { 1 }
unsafe extern "C" fn hid_elem_zero_u8(_el: CFTypeRef) -> u8 { 0 }
unsafe extern "C" fn hid_elem_null_cf(_el: CFTypeRef) -> CFTypeRef { std::ptr::null() }
unsafe extern "C" fn hid_elem_prop(_el: CFTypeRef, _key: CFTypeRef) -> CFTypeRef { std::ptr::null() }

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    surface::consts(n).or_else(|| surface::lookup(n)).or_else(|| lookup(n))
}

fn lookup(n: &str) -> Option<u64> {
    Some(match n {
        "IOServiceMatching" => io_service_matching as u64,
        "IOServiceNameMatching" => io_service_name_matching as u64,
        "IOBSDNameMatching" => io_bsd_name_matching as u64,
        "IORegistryEntryIDMatching" => io_registry_id_matching as u64,
        "IOServiceGetMatchingService" => io_service_get_matching as u64,
        "IOServiceGetMatchingServices" => io_service_get_matchings as u64,
        "IOCreatePlugInInterfaceForService" => io_create_plugin as u64,
        "IODestroyPlugInInterface" => io_destroy_plugin as u64,
        "IOObjectRelease" => io_object_release as u64,
        "IOServiceOpen" => io_service_open as u64,
        "IOServiceClose" => io_object_release as u64,
        "IOConnectCallMethod" => io_connect_call_method as u64,
        "IOConnectCallStructMethod" => io_connect_call_struct_method as u64,
        "IOConnectCallScalarMethod" => io_connect_call_scalar_method as u64,
        "IOConnectCallAsyncMethod" => io_connect_call_async_method as u64,
        "IOConnectCallAsyncStructMethod" => io_connect_call_async_struct_method as u64,
        "IOConnectCallAsyncScalarMethod" => io_connect_call_async_scalar_method as u64,
        "IOConnectSetCFProperty" => io_connect_set_cf_prop as u64,
        "IOConnectSetCFProperties" => io_connect_set_cf_props as u64,
        "IOConnectMapMemory" | "IOConnectMapMemory64" => io_connect_map_memory as u64,
        "IOConnectUnmapMemory" | "IOConnectUnmapMemory64" => io_connect_unmap_memory as u64,
        "IOObjectRetain" => io_object_retain as u64,
        "IOObjectConformsTo" => io_object_conforms as u64,
        "IOIteratorNext" => io_iterator_next as u64,
        "IOIteratorReset" => io_iterator_reset as u64,
        "IOIteratorIsValid" => io_iterator_is_valid as u64,
        "IORegistryEntryCreateCFProperty" => io_reg_create_prop as u64,
        "IORegistryEntryCreateCFProperties" => io_reg_create_props as u64,
        "IODisplayCreateInfoDictionary" => io_display_create_info_dict as u64,
        "IORegistryEntrySearchCFProperty" => io_reg_search_prop as u64,
        "IORegistryEntryFromPath" => io_reg_from_path as u64,
        "IORegistryEntryGetName" => io_reg_get_name as u64,
        "IORegistryEntryGetParentEntry" => io_reg_get_parent as u64,
        "IORegistryEntryGetChildIterator" => io_reg_get_child_iter as u64,
        "IORegistryEntryGetPath" => io_reg_get_path as u64,
        "IORegistryEntryGetRegistryEntryID" => io_reg_get_id as u64,
        "IORegistryEntryCreateIterator" => io_reg_create_iterator as u64,
        "IOServiceWaitQuiet" => io_service_wait_quiet as u64,
        "IOMainPort" => io_main_port as u64,
        "IOMasterPort" => io_main_port as u64,
        "kIOMainPortDefault" | "kIOMasterPortDefault" => {
            static P: u32 = 0;
            &P as *const u32 as u64
        }
        "IOPMAssertionCreateWithName" => iopm_assert as u64,
        "IOPMAssertionRelease" => iopm_release as u64,
        "IOPMCopyAssertionsByProcess" => iopm_copy_assertions_by_process as u64,
        "IOPMCopyCPUPowerStatus" => iopm_cpu_status as u64,
        "IOPSCopyPowerSourcesInfo" => iops_copy_info as u64,
        "IOPSCopyPowerSourcesList" => iops_copy_list as u64,
        "IOPSGetPowerSourceDescription" => iops_get_desc as u64,
        "IOPSNotificationCreateRunLoopSource" => iops_notify_source as u64,
        "IONotificationPortCreate" => io_note_create as u64,
        "IONotificationPortDestroy" => io_note_destroy as u64,
        "IONotificationPortGetRunLoopSource" => io_note_runloop as u64,
        "IONotificationPortSetDispatchQueue" => io_note_set_queue as u64,
        "IOServiceAddInterestNotification" => io_service_add_interest as u64,
        "IOServiceAddMatchingNotification" => io_service_add_matching as u64,
        "IORegisterForSystemPower" => io_register_system_power as u64,
        "IODeregisterForSystemPower" => io_deregister_system_power as u64,
        "IOAllowPowerChange" => io_allow_power as u64,
        "IOCancelPowerChange" => io_cancel_power as u64,
        "IOBluetoothPreferenceSetControllerPowerState" => io_bluetooth_set_power as u64,
        "IOHIDManagerCreate" => hid_manager_create as u64,
        "IOHIDManagerGetTypeID" => hid_manager_type as u64,
        "IOHIDManagerOpen" => hid_manager_open as u64,
        "IOHIDManagerClose" => hid_manager_close as u64,
        "IOHIDManagerSetDeviceMatching" => hid_manager_set_matching as u64,
        "IOHIDManagerSetDeviceMatchingMultiple" => hid_manager_set_multiple as u64,
        "IOHIDManagerScheduleWithRunLoop" => hid_manager_sched as u64,
        "IOHIDManagerUnscheduleFromRunLoop" => hid_manager_unsched as u64,
        "IOHIDManagerRegisterDeviceMatchingCallback" => hid_manager_reg_match as u64,
        "IOHIDManagerRegisterDeviceRemovalCallback" => hid_manager_reg_remove as u64,
        "IOHIDManagerRegisterInputValueCallback" => hid_manager_reg_input as u64,
        "IOHIDManagerCopyDevices" => hid_manager_devices as u64,
        "IOHIDCheckAccess" => hid_check_access as u64,
        "IOHIDDeviceGetTypeID" => hid_device_type as u64,
        "IOHIDDeviceCreate" => hid_device_create as u64,
        "IOHIDDeviceOpen" => hid_device_open as u64,
        "IOHIDDeviceClose" => hid_device_close as u64,
        "IOHIDDeviceGetProperty" => hid_device_prop as u64,
        "IOHIDDeviceGetService" => hid_device_service as u64,
        "IOHIDDeviceCopyMatchingElements" => hid_device_elements as u64,
        "IOHIDDeviceScheduleWithRunLoop" => hid_device_sched as u64,
        "IOHIDDeviceUnscheduleFromRunLoop" => hid_device_unsched as u64,
        "IOHIDDeviceRegisterInputReportCallback" => hid_device_reg_report as u64,
        "IOHIDDeviceRegisterInputValueCallback" => hid_device_reg_input_val as u64,
        "IOHIDDeviceGetValue" => hid_device_get_value as u64,
        "IOHIDDeviceSetValueMultiple" => hid_device_set_val_mult as u64,
        "IOHIDDeviceGetReport" => hid_device_get_report as u64,
        "IOHIDDeviceSetReport" => hid_device_set_report as u64,
        "IOHIDElementGetTypeID" => hid_element_type as u64,
        "IOHIDElementGetCookie" => hid_elem_zero_u32 as u64,
        "IOHIDElementGetCollectionType" => hid_elem_zero_u32 as u64,
        "IOHIDElementGetName" => hid_elem_null_cf as u64,
        "IOHIDElementGetProperty" => hid_elem_prop as u64,
        "IOHIDElementGetPhysicalMax" => hid_elem_zero_i64 as u64,
        "IOHIDElementGetPhysicalMin" => hid_elem_zero_i64 as u64,
        "IOHIDElementGetReportCount" => hid_elem_one_u32 as u64,
        "IOHIDElementGetUnit" => hid_elem_zero_u32 as u64,
        "IOHIDElementGetUnitExponent" => hid_elem_zero_u32 as u64,
        "IOHIDElementHasNullState" | "IOHIDElementHasPreferredState" | "IOHIDElementIsArray" | "IOHIDElementIsNonLinear" | "IOHIDElementIsRelative" | "IOHIDElementIsWrapping" => hid_elem_zero_u8 as u64,
        "IOHIDElementGetLogicalMax" => hid_elem_logical_max as u64,
        "IOHIDElementGetLogicalMin" => hid_elem_logical_min as u64,
        "IOHIDElementGetReportID" => hid_elem_report_id as u64,
        "IOHIDElementGetReportSize" => hid_elem_report_size as u64,
        "IOHIDElementGetType" => hid_elem_type as u64,
        "IOHIDElementGetUsage" => hid_elem_usage as u64,
        "IOHIDElementGetUsagePage" => hid_elem_usage_page as u64,
        "IOHIDElementGetParent" => hid_element_parent as u64,
        "IOHIDElementGetDevice" => hid_element_device as u64,
        "IOHIDValueGetTypeID" => hid_value_type as u64,
        "IOHIDValueCreateWithIntegerValue" => hid_value_create_with_int as u64,
        "IOHIDValueCreateWithBytes" => hid_value_create_with_bytes as u64,
        "IOHIDValueGetIntegerValue" => hid_value_int as u64,
        "IOHIDValueGetLength" => hid_value_len as u64,
        "IOHIDValueGetElement" => hid_value_element as u64,
        "IOHIDValueGetBytePtr" => hid_value_bytes as u64,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_id_is_stable_per_bundle() {
        let (a, ua) = machine_identity("com.example.one");
        let (b, ub) = machine_identity("com.example.one");
        let (c, _) = machine_identity("com.example.two");
        assert_eq!(a, b);
        assert_eq!(ua, ub);
        assert_ne!(a, c);
        assert_eq!(a.len(), 16);
        assert_eq!(ua.len(), 36);
        let dict = unsafe { io_service_matching(b"IOPlatformExpertDevice\0".as_ptr() as *const i8) };
        let svc = unsafe { io_service_get_matching(0, dict) };
        assert_ne!(svc, 0);
        let key = cf::str_new("IOPlatformSerialNumber");
        let serial = unsafe { io_reg_create_prop(svc, key, std::ptr::null(), 0) };
        assert_eq!(cf::str_get(serial).as_deref(), Some(machine_identity(&cf::bundle_id()).0.as_str()));
        cf::drop_cf(key);
        cf::drop_cf(serial);
    }

    #[test]
    fn keep_awake_inhibit_roundtrip() {
        let ty = cf::str_new("PreventUserIdleSystemSleep");
        let name = cf::str_new("obuntu-mac-test");
        let mut id = 0u32;
        let rc = unsafe { iopm_assert(ty, 255, name, &mut id) };
        assert_eq!(rc, 0, "logind Inhibit");
        assert_ne!(id, 0);
        assert_eq!(unsafe { iopm_release(id) }, 0);
        cf::drop_cf(ty);
        cf::drop_cf(name);
    }

    #[test]
    fn hid_descriptor_parser_and_linux_hidraw_enumeration_work() {
        // Standard USB HID mouse report descriptor (Generic Desktop / Mouse, 3 buttons + X/Y axes).
        let mouse_desc: &[u8] = &[
            0x05, 0x01, // Usage Page (Generic Desktop)
            0x09, 0x02, // Usage (Mouse)
            0xA1, 0x01, // Collection (Application)
            0x85, 0x01, //   Report ID (1)
            0x09, 0x01, //   Usage (Pointer)
            0xA1, 0x00, //   Collection (Physical)
            0x05, 0x09, //     Usage Page (Button)
            0x19, 0x01, //     Usage Minimum (1)
            0x29, 0x03, //     Usage Maximum (3)
            0x15, 0x00, //     Logical Minimum (0)
            0x25, 0x01, //     Logical Maximum (1)
            0x95, 0x03, //     Report Count (3)
            0x75, 0x01, //     Report Size (1)
            0x81, 0x02, //     Input (Data,Var,Abs)
            0x05, 0x01, //     Usage Page (Generic Desktop)
            0x09, 0x30, //     Usage (X)
            0x09, 0x31, //     Usage (Y)
            0x15, 0x81, //     Logical Minimum (-127)
            0x25, 0x7F, //     Logical Maximum (127)
            0x75, 0x08, //     Report Size (8)
            0x95, 0x02, //     Report Count (2)
            0x81, 0x06, //     Input (Data,Var,Rel)
            0xC0,       //   End Collection
            0xC0,       // End Collection
        ];
        let (up, u, elems) = parse_hid_report_descriptor(mouse_desc);
        assert_eq!((up, u), (0x01, 0x02));
        // 2 collections + 3 buttons + 2 axes = 7 elements
        assert_eq!(elems.len(), 7);
        assert_eq!(elems[2].elem_type, 2); // Button
        assert_eq!(elems[2].usage_page, 0x09);
        assert_eq!(elems[2].usage, 1);
        assert_eq!(elems[5].elem_type, 3); // Axis X
        assert_eq!(elems[5].logical_min, -127);
        assert_eq!(elems[5].logical_max, 127);
        assert_eq!(elems[5].report_id, 1);

        // Kernel user-client traps resolve cleanly and return kIOReturnUnsupported instead of aborting.
        assert!(resolve("_IOServiceOpen").is_some());
        assert!(resolve("_IOConnectCallMethod").is_some());
        assert!(resolve("_IOConnectCallStructMethod").is_some());
        let mut conn = 99u32;
        assert_eq!(unsafe { io_service_open(0, 0, 0, &mut conn) }, UNSUPPORTED);
        assert_eq!(conn, 0);
        let mut out_sz = 16usize;
        assert_eq!(unsafe { io_connect_call_struct_method(0, 0, std::ptr::null(), 0, std::ptr::null_mut(), &mut out_sz) }, UNSUPPORTED);
        assert_eq!(out_sz, 0);

        // Live Linux `/sys/class/hidraw` enumeration via IOHIDManager
        let mgr = unsafe { hid_manager_create(std::ptr::null(), 0) };
        let set = unsafe { hid_manager_devices(mgr) };
        let vals = cf_bridge::set_values(set);
        if Path::new("/sys/class/hidraw/hidraw0").exists() {
            assert!(!vals.is_empty(), "expected live hidraw devices from /sys/class/hidraw");
            let dev = vals[0];
            let k_prod = cf::str_new("Product");
            let prod = unsafe { hid_device_prop(dev, k_prod) };
            cf::drop_cf(k_prod);
            assert!(!cf::str_get(prod).unwrap_or_default().is_empty());
            cf::drop_cf(prod);
            let el_arr = unsafe { hid_device_elements(dev, std::ptr::null()) };
            let el_list = cf::array_get(el_arr).unwrap_or_default();
            assert!(!el_list.is_empty(), "expected parsed HID report descriptor elements");
            cf::drop_cf(el_arr);
        }
        cf::drop_cf(set);
        cf::drop_cf(mgr);
    }

    #[test]
    fn iops_notification_source_is_non_null_runloop_source() {
        let src = unsafe { iops_notify_source(std::ptr::null(), std::ptr::null_mut()) };
        assert!(!src.is_null(), "IOPSNotificationCreateRunLoopSource must return a valid CFRunLoopSourceRef");
        cf::drop_cf(src);
    }
}
