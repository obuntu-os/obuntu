//! CoreBluetooth (`CBCentralManager`, `CBPeripheral`, `CBService`, `CBCharacteristic`,
//! `CBDescriptor`, `CBUUID`, `CBPeripheralManager`) and `IOBluetooth` discovery classes,
//! backed by Linux BlueZ over the system D-Bus (`org.bluez`).

use super::dbus::{Bus, Rule, V};
use super::objc_util::{self as ou, States};
use crate::frameworks::corefoundation::cf::{bridge, CFTypeRef};
use crate::frameworks::services::constant_str;
use std::collections::HashMap;
use std::sync::OnceLock;

const BLUEZ: &str = "org.bluez";
const IF_ADAPTER: &str = "org.bluez.Adapter1";
const IF_DEVICE: &str = "org.bluez.Device1";
const IF_SERVICE: &str = "org.bluez.GattService1";
const IF_CHAR: &str = "org.bluez.GattCharacteristic1";
const IF_DESC: &str = "org.bluez.GattDescriptor1";

// CBManagerState
pub const CB_STATE_UNKNOWN: i64 = 0;
pub const CB_STATE_RESETTING: i64 = 1;
pub const CB_STATE_UNSUPPORTED: i64 = 2;
pub const CB_STATE_UNAUTHORIZED: i64 = 3;
pub const CB_STATE_POWERED_OFF: i64 = 4;
pub const CB_STATE_POWERED_ON: i64 = 5;

// CBPeripheralState
pub const CB_PERIPH_DISCONNECTED: i64 = 0;
pub const CB_PERIPH_CONNECTING: i64 = 1;
pub const CB_PERIPH_CONNECTED: i64 = 2;
pub const CB_PERIPH_DISCONNECTING: i64 = 3;

// ------------------------------------------------------------------ Bluetooth UUID normalization

const BT_BASE_TAIL: [u8; 12] = [0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0x80, 0x5f, 0x9b, 0x34, 0xfb];

pub fn parse_bt_uuid_bytes(s: &str) -> Option<Vec<u8>> {
    let hex: String = s.trim().chars().filter(|c| *c != '-').collect();
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match hex.len() {
        4 | 8 | 32 => {
            let mut out = Vec::with_capacity(hex.len() / 2);
            for i in (0..hex.len()).step_by(2) {
                out.push(u8::from_str_radix(&hex[i..i + 2], 16).ok()?);
            }
            Some(out)
        }
        _ => None,
    }
}

pub fn expand_128(bytes: &[u8]) -> [u8; 16] {
    let mut full = [0u8; 16];
    match bytes.len() {
        2 => {
            full[2] = bytes[0];
            full[3] = bytes[1];
            full[4..16].copy_from_slice(&BT_BASE_TAIL);
        }
        4 => {
            full[0..4].copy_from_slice(bytes);
            full[4..16].copy_from_slice(&BT_BASE_TAIL);
        }
        16 => full.copy_from_slice(bytes),
        _ => {}
    }
    full
}

pub fn format_uuid_128(b: &[u8; 16], upper: bool) -> String {
    let s = format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    );
    if upper { s.to_ascii_uppercase() } else { s }
}

pub fn canonical_cbuuid_string(bytes: &[u8]) -> String {
    match bytes.len() {
        2 => format!("{:02X}{:02X}", bytes[0], bytes[1]),
        4 => format!("{:02X}{:02X}{:02X}{:02X}", bytes[0], bytes[1], bytes[2], bytes[3]),
        16 => {
            let mut arr = [0u8; 16];
            arr.copy_from_slice(bytes);
            format_uuid_128(&arr, true)
        }
        _ => String::new(),
    }
}

/// Deterministic NSUUID string from a BlueZ device D-Bus path / MAC address.
pub fn device_uuid_string(seed: &str) -> String {
    let mut h1: u64 = 0xcbf29ce484222325;
    let mut h2: u64 = 0x84222325cbf29ce4;
    for (i, b) in seed.bytes().enumerate() {
        if i & 1 == 0 {
            h1 ^= b as u64;
            h1 = h1.wrapping_mul(0x100000001b3);
        } else {
            h2 ^= b as u64;
            h2 = h2.wrapping_mul(0x100000001b3);
        }
    }
    let mut bytes = [0u8; 16];
    bytes[0..8].copy_from_slice(&h1.to_be_bytes());
    bytes[8..16].copy_from_slice(&h2.to_be_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format_uuid_128(&bytes, true)
}

fn make_nsuuid(uuid_str: &str) -> u64 {
    let c = ou::cls("NSUUID");
    if c == 0 {
        return 0;
    }
    let a = ou::send(c, "alloc", &[]);
    ou::autorelease(ou::send(a, "initWithUUIDString:", &[ou::ns(uuid_str)]))
}

// ------------------------------------------------------------------ CBUUID

#[derive(Default, Clone)]
struct UuidState {
    bytes: Vec<u8>,
}
static UUIDS: States<UuidState> = States::new();

fn make_cbuuid_bytes(bytes: Vec<u8>) -> u64 {
    let o = ou::new_inst("CBUUID");
    ou::lock(&UUIDS.of(o)).bytes = bytes;
    o
}

fn make_cbuuid_str(s: &str) -> u64 {
    let Some(mut b) = parse_bt_uuid_bytes(s) else {
        return 0;
    };
    // Shorten standard Bluetooth Base 16-bit UUIDs from BlueZ when appropriate, or keep 128-bit.
    if b.len() == 16 && b[0..2] == [0, 0] && b[4..16] == BT_BASE_TAIL {
        b = vec![b[2], b[3]];
    }
    make_cbuuid_bytes(b)
}

fn cbuuid_128(obj: u64) -> Option<[u8; 16]> {
    UUIDS.peek(obj).map(|st| expand_128(&ou::lock(&st).bytes))
}

unsafe extern "C" fn uuid_with_str(_cls: u64, _sel: u64, s: u64) -> u64 {
    parse_bt_uuid_bytes(&ou::text(s)).map(make_cbuuid_bytes).unwrap_or(0)
}
unsafe extern "C" fn uuid_with_data(_cls: u64, _sel: u64, d: u64) -> u64 {
    match ou::data_bytes(d) {
        Some(b) if matches!(b.len(), 2 | 4 | 16) => make_cbuuid_bytes(b),
        _ => 0,
    }
}
unsafe extern "C" fn uuid_with_nsuuid(_cls: u64, _sel: u64, u: u64) -> u64 {
    let s = ou::text(ou::send(u, "UUIDString", &[]));
    parse_bt_uuid_bytes(&s).map(make_cbuuid_bytes).unwrap_or(0)
}
unsafe extern "C" fn uuid_with_cfuuid(_cls: u64, _sel: u64, u: u64) -> u64 {
    if u == 0 {
        return 0;
    }
    let b = bridge::uuid_bytes(u as CFTypeRef);
    make_cbuuid_bytes(b.to_vec())
}
unsafe extern "C" fn uuid_data(this: u64, _sel: u64) -> u64 {
    let b = ou::lock(&UUIDS.of(this)).bytes.clone();
    ou::ns_data(&b)
}
unsafe extern "C" fn uuid_string(this: u64, _sel: u64) -> u64 {
    let b = ou::lock(&UUIDS.of(this)).bytes.clone();
    ou::ns(&canonical_cbuuid_string(&b))
}
unsafe extern "C" fn uuid_is_equal(this: u64, _sel: u64, other: u64) -> u8 {
    u8::from(match (cbuuid_128(this), cbuuid_128(other)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    })
}
unsafe extern "C" fn uuid_hash(this: u64, _sel: u64) -> u64 {
    cbuuid_128(this)
        .map(|b| u64::from_le_bytes(b[0..8].try_into().unwrap()) ^ u64::from_le_bytes(b[8..16].try_into().unwrap()))
        .unwrap_or(0)
}
unsafe extern "C" fn uuid_copy_zone(this: u64, _sel: u64, _z: u64) -> u64 {
    ou::retain(this)
}
unsafe extern "C" fn uuid_dealloc(this: u64, _sel: u64) {
    UUIDS.remove(this);
}

// ------------------------------------------------------------------ BlueZ D-Bus helpers

fn bluez_objects() -> Option<Vec<(String, V)>> {
    let bus = Bus::system()?;
    let owned = bus
        .call_timeout(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            &[V::s(BLUEZ)],
            1_500,
        )
        .ok()
        .and_then(|v| v.into_iter().next())
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !owned {
        return None;
    }
    bus.managed_objects_timeout(BLUEZ, "/", 2_000).ok()
}

/// Find the primary BlueZ adapter `(object_path, powered)`.
pub fn primary_adapter() -> Option<(String, bool)> {
    let objs = bluez_objects()?;
    for (path, ifaces) in objs {
        if let Some(ad) = ifaces.get(IF_ADAPTER) {
            let powered = ad.get("Powered").and_then(V::as_bool).unwrap_or(false);
            return Some((path, powered));
        }
    }
    None
}

pub fn current_manager_state() -> i64 {
    match primary_adapter() {
        Some((_, true)) => CB_STATE_POWERED_ON,
        Some((_, false)) => CB_STATE_POWERED_OFF,
        None => CB_STATE_UNSUPPORTED,
    }
}

pub fn flags_to_cb_properties(flags: &[String]) -> u64 {
    let mut p = 0u64;
    for f in flags {
        match f.as_str() {
            "broadcast" => p |= 0x01,
            "read" => p |= 0x02,
            "write-without-response" => p |= 0x04,
            "write" => p |= 0x08,
            "notify" => p |= 0x10,
            "indicate" => p |= 0x20,
            "authenticated-signed-writes" => p |= 0x40,
            "extended-properties" => p |= 0x80,
            "encrypt-read" | "encrypt-authenticated-read" => p |= 0x02 | 0x100,
            "encrypt-write" | "encrypt-authenticated-write" => p |= 0x08 | 0x100,
            _ => {}
        }
    }
    p
}

pub fn build_adv_dict_from_device(dev_props: &V) -> u64 {
    let mut pairs: Vec<(&str, u64)> = Vec::new();
    if let Some(name) = dev_props
        .get("Name")
        .and_then(V::as_str)
        .or_else(|| dev_props.get("Alias").and_then(V::as_str))
    {
        if !name.is_empty() {
            pairs.push(("kCBAdvDataLocalName", ou::ns(name)));
        }
    }
    let uuids = dev_props.get("UUIDs").map(V::as_strings).unwrap_or_default();
    if !uuids.is_empty() {
        let cb_uuids: Vec<u64> = uuids.iter().map(|u| make_cbuuid_str(u)).filter(|x| *x != 0).collect();
        if !cb_uuids.is_empty() {
            pairs.push(("kCBAdvDataServiceUUIDs", ou::ns_array(&cb_uuids)));
        }
    }
    if let Some(V::Array(_, entries)) = dev_props.get("ManufacturerData") {
        let mut mbytes = Vec::new();
        for e in entries {
            if let V::Entry(k, v) = e {
                if let (Some(company), Some(payload)) = (k.as_i64(), v.as_bytes()) {
                    mbytes.extend_from_slice(&(company as u16).to_le_bytes());
                    mbytes.extend_from_slice(&payload);
                    break;
                }
            }
        }
        if !mbytes.is_empty() {
            pairs.push(("kCBAdvDataManufacturerData", ou::ns_data(&mbytes)));
        }
    }
    if let Some(sdata) = dev_props.get("ServiceData") {
        let mut spairs = Vec::new();
        for (u, val) in sdata.entries() {
            let cu = make_cbuuid_str(&u);
            if cu != 0 {
                if let Some(b) = val.as_bytes() {
                    spairs.push((cu, ou::ns_data(&b)));
                }
            }
        }
        if !spairs.is_empty() {
            pairs.push(("kCBAdvDataServiceData", ou::ns_dict_obj(&spairs)));
        }
    }
    if let Some(tx) = dev_props.get("TxPower").and_then(V::as_i64) {
        pairs.push(("kCBAdvDataTxPowerLevel", ou::ns_num_i(tx)));
    }
    pairs.push(("kCBAdvDataIsConnectable", ou::ns_bool(true)));
    ou::ns_dict(&pairs)
}

// ------------------------------------------------------------------ GATT objects

#[derive(Default)]
struct ServiceState {
    path: String,
    uuid: u64,
    primary: bool,
    peripheral: u64, // weak
    characteristics: Vec<u64>,
    included: Vec<u64>,
}
static SERVICES: States<ServiceState> = States::new();

#[derive(Default)]
struct CharState {
    path: String,
    uuid: u64,
    service: u64, // weak
    properties: u64,
    value: u64, // retained NSData
    notifying: bool,
    descriptors: Vec<u64>,
}
static CHARS: States<CharState> = States::new();

#[derive(Default)]
struct DescState {
    path: String,
    uuid: u64,
    characteristic: u64, // weak
    value: u64,
}
static DESCS: States<DescState> = States::new();

#[derive(Default)]
struct PeriphState {
    path: String,
    address: String,
    uuid_str: String,
    name: String,
    state: i64,
    rssi: i64,
    delegate: u64, // weak
    queue: u64,
    services: Vec<u64>,
}
static PERIPHS: States<PeriphState> = States::new();

#[derive(Default)]
struct CentralState {
    delegate: u64, // weak
    queue: u64,
    state: i64,
    scanning: bool,
    adapter_path: String,
    scan_uuids: Vec<[u8; 16]>,
    peripherals: HashMap<String, u64>, // dbus path -> retained CBPeripheral
}
static CENTRALS: States<CentralState> = States::new();

fn ensure_bluez_signal_watcher() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let Some(bus) = Bus::system() else { return };
        let rule = Rule {
            path_namespace: Some("/org/bluez".into()),
            ..Default::default()
        };
        bus.subscribe(rule, |sig| {
            if sig.iface == "org.freedesktop.DBus.Properties" && sig.member == "PropertiesChanged" {
                let Some(changed_iface) = sig.args.first().and_then(V::as_str) else { return };
                let Some(changed) = sig.args.get(1) else { return };
                match changed_iface {
                    IF_ADAPTER => {
                        if let Some(p) = changed.get("Powered").and_then(V::as_bool) {
                            let new_state = if p { CB_STATE_POWERED_ON } else { CB_STATE_POWERED_OFF };
                            for (cm, st) in CENTRALS.all() {
                                let (del, q) = {
                                    let mut g = ou::lock(&st);
                                    g.state = new_state;
                                    (g.delegate, g.queue)
                                };
                                if ou::responds(del, "centralManagerDidUpdateState:") {
                                    ou::run_on(q, move || {
                                        ou::send(del, "centralManagerDidUpdateState:", &[cm]);
                                    });
                                }
                            }
                        }
                    }
                    IF_CHAR => {
                        if let Some(bytes) = changed.get("Value").and_then(V::as_bytes) {
                            for (ch, cst) in CHARS.all() {
                                let (match_path, svc) = {
                                    let g = ou::lock(&cst);
                                    (g.path == sig.path, g.service)
                                };
                                if !match_path {
                                    continue;
                                }
                                let periph = SERVICES.peek(svc).map(|s| ou::lock(&s).peripheral).unwrap_or(0);
                                let (del, q) = PERIPHS
                                    .peek(periph)
                                    .map(|p| {
                                        let g = ou::lock(&p);
                                        (g.delegate, g.queue)
                                    })
                                    .unwrap_or((0, 0));
                                let bclone = bytes.clone();
                                ou::run_on(q, move || {
                                    let d = ou::retain(ou::ns_data(&bclone));
                                    if let Some(cs) = CHARS.peek(ch) {
                                        let mut cg = ou::lock(&cs);
                                        ou::release(cg.value);
                                        cg.value = d;
                                    }
                                    if ou::responds(del, "peripheral:didUpdateValueForCharacteristic:error:") {
                                        ou::send(del, "peripheral:didUpdateValueForCharacteristic:error:", &[periph, ch, 0]);
                                    }
                                });
                            }
                        }
                    }
                    _ => {}
                }
            }
        });
    });
}

fn get_or_make_peripheral(cm_state: &mut CentralState, path: &str, dev_props: &V) -> u64 {
    if let Some(&existing) = cm_state.peripherals.get(path) {
        let pst = PERIPHS.of(existing);
        let mut pg = ou::lock(&pst);
        if let Some(n) = dev_props.get("Name").and_then(V::as_str).or_else(|| dev_props.get("Alias").and_then(V::as_str)) {
            pg.name = n.to_string();
        }
        if let Some(conn) = dev_props.get("Connected").and_then(V::as_bool) {
            pg.state = if conn { CB_PERIPH_CONNECTED } else { CB_PERIPH_DISCONNECTED };
        }
        if let Some(r) = dev_props.get("RSSI").and_then(V::as_i64) {
            pg.rssi = r;
        }
        return existing;
    }
    let p = ou::alloc_init("CBPeripheral");
    let addr = dev_props.get("Address").and_then(V::as_str).unwrap_or(path).to_string();
    let name = dev_props
        .get("Name")
        .and_then(V::as_str)
        .or_else(|| dev_props.get("Alias").and_then(V::as_str))
        .unwrap_or("")
        .to_string();
    let connected = dev_props.get("Connected").and_then(V::as_bool).unwrap_or(false);
    let rssi = dev_props.get("RSSI").and_then(V::as_i64).unwrap_or(-60);
    {
        let pst = PERIPHS.of(p);
        let mut pg = ou::lock(&pst);
        pg.path = path.to_string();
        pg.uuid_str = device_uuid_string(&addr);
        pg.address = addr;
        pg.name = name;
        pg.state = if connected { CB_PERIPH_CONNECTED } else { CB_PERIPH_DISCONNECTED };
        pg.rssi = rssi;
        pg.queue = cm_state.queue;
    }
    cm_state.peripherals.insert(path.to_string(), p);
    p
}

// ------------------------------------------------------------------ CBCentralManager methods

unsafe extern "C" fn mgr_authorization(_this: u64, _sel: u64) -> i64 {
    if Bus::system().is_some() { 3 } else { 0 }
}

unsafe extern "C" fn cm_init(this: u64, _sel: u64) -> u64 {
    cm_init_opts(this, 0, 0, 0, 0)
}
unsafe extern "C" fn cm_init_dq(this: u64, _sel: u64, del: u64, q: u64) -> u64 {
    cm_init_opts(this, 0, del, q, 0)
}
unsafe extern "C" fn cm_init_opts(this: u64, _sel: u64, del: u64, q: u64, _opts: u64) -> u64 {
    ensure_bluez_signal_watcher();
    let (adapter_path, state) = match primary_adapter() {
        Some((p, true)) => (p, CB_STATE_POWERED_ON),
        Some((p, false)) => (p, CB_STATE_POWERED_OFF),
        None => (String::new(), CB_STATE_UNSUPPORTED),
    };
    {
        let st = CENTRALS.of(this);
        let mut g = ou::lock(&st);
        g.delegate = del;
        g.queue = q;
        g.state = state;
        g.adapter_path = adapter_path;
    }
    if ou::responds(del, "centralManagerDidUpdateState:") {
        ou::run_on(q, move || {
            ou::send(del, "centralManagerDidUpdateState:", &[this]);
        });
    }
    this
}

unsafe extern "C" fn cm_state(this: u64, _sel: u64) -> i64 {
    let st = CENTRALS.of(this);
    let mut g = ou::lock(&st);
    g.state = current_manager_state();
    g.state
}
unsafe extern "C" fn cm_delegate(this: u64, _sel: u64) -> u64 {
    ou::lock(&CENTRALS.of(this)).delegate
}
unsafe extern "C" fn cm_set_delegate(this: u64, _sel: u64, del: u64) {
    let q = {
        let st = CENTRALS.of(this);
        let mut g = ou::lock(&st);
        g.delegate = del;
        g.queue
    };
    if ou::responds(del, "centralManagerDidUpdateState:") {
        ou::run_on(q, move || {
            ou::send(del, "centralManagerDidUpdateState:", &[this]);
        });
    }
}
unsafe extern "C" fn cm_is_scanning(this: u64, _sel: u64) -> u8 {
    u8::from(ou::lock(&CENTRALS.of(this)).scanning)
}

unsafe extern "C" fn cm_scan(this: u64, _sel: u64, svc_uuids: u64, opts: u64) {
    let mut filter_128: Vec<[u8; 16]> = Vec::new();
    let mut filter_strs: Vec<String> = Vec::new();
    for u in ou::array_items(svc_uuids) {
        if let Some(b) = cbuuid_128(u) {
            filter_128.push(b);
            filter_strs.push(format_uuid_128(&b, false));
        }
    }
    let allow_dup = ou::num_i64(ou::dict_get(opts, "kCBScanOptionAllowDuplicates")).unwrap_or(0) != 0;
    let (adapter_path, del, q) = {
        let st = CENTRALS.of(this);
        let mut g = ou::lock(&st);
        if g.state != CB_STATE_POWERED_ON {
            return;
        }
        g.scanning = true;
        g.scan_uuids = filter_128.clone();
        (g.adapter_path.clone(), g.delegate, g.queue)
    };
    if let Some(bus) = Bus::system() {
        if !adapter_path.is_empty() {
            let mut fitems = Vec::new();
            if !filter_strs.is_empty() {
                fitems.push(("UUIDs", V::strs(&filter_strs)));
            }
            if allow_dup {
                fitems.push(("DuplicateData", V::Bool(true)));
            }
            let _ = bus.call(BLUEZ, &adapter_path, IF_ADAPTER, "SetDiscoveryFilter", &[V::dict_sv(fitems)]);
            let _ = bus.call(BLUEZ, &adapter_path, IF_ADAPTER, "StartDiscovery", &[]);
        }
    }
    // Deliver already-known BlueZ devices matching the service filter immediately on the queue.
    if let Some(objs) = bluez_objects() {
        let mut matches = Vec::new();
        {
            let st = CENTRALS.of(this);
            let mut g = ou::lock(&st);
            for (path, ifaces) in objs {
                let Some(dev) = ifaces.get(IF_DEVICE) else { continue };
                if !filter_128.is_empty() {
                    let dev_uuids: Vec<[u8; 16]> = dev
                        .get("UUIDs")
                        .map(V::as_strings)
                        .unwrap_or_default()
                        .iter()
                        .filter_map(|s| parse_bt_uuid_bytes(s).map(|b| expand_128(&b)))
                        .collect();
                    if !filter_128.iter().any(|want| dev_uuids.contains(want)) {
                        continue;
                    }
                }
                let p = get_or_make_peripheral(&mut g, &path, dev);
                let rssi = dev.get("RSSI").and_then(V::as_i64).unwrap_or(-60);
                matches.push((p, dev.clone(), rssi));
            }
        }
        if ou::responds(del, "centralManager:didDiscoverPeripheral:advertisementData:RSSI:") {
            ou::run_on(q, move || {
                for (p, dev, rssi) in matches {
                    let adv = build_adv_dict_from_device(&dev);
                    let rnum = ou::ns_num_i(rssi);
                    ou::send(del, "centralManager:didDiscoverPeripheral:advertisementData:RSSI:", &[this, p, adv, rnum]);
                }
            });
        }
    }
}

unsafe extern "C" fn cm_stop_scan(this: u64, _sel: u64) {
    let adapter_path = {
        let st = CENTRALS.of(this);
        let mut g = ou::lock(&st);
        if !g.scanning {
            return;
        }
        g.scanning = false;
        g.adapter_path.clone()
    };
    if let (Some(bus), false) = (Bus::system(), adapter_path.is_empty()) {
        let _ = bus.call(BLUEZ, &adapter_path, IF_ADAPTER, "StopDiscovery", &[]);
    }
}

unsafe extern "C" fn cm_retrieve_with_ids(this: u64, _sel: u64, ids: u64) -> u64 {
    let want: Vec<String> = ou::array_items(ids)
        .into_iter()
        .map(|u| ou::text(ou::send(u, "UUIDString", &[])).to_ascii_uppercase())
        .filter(|s| !s.is_empty())
        .collect();
    let mut found = Vec::new();
    if let Some(objs) = bluez_objects() {
        let st = CENTRALS.of(this);
        let mut g = ou::lock(&st);
        for (path, ifaces) in objs {
            let Some(dev) = ifaces.get(IF_DEVICE) else { continue };
            let addr = dev.get("Address").and_then(V::as_str).unwrap_or(&path);
            let uid = device_uuid_string(addr);
            if want.contains(&uid) {
                found.push(get_or_make_peripheral(&mut g, &path, dev));
            }
        }
    }
    ou::ns_array(&found)
}

unsafe extern "C" fn cm_retrieve_connected(this: u64, _sel: u64, svc_uuids: u64) -> u64 {
    let want: Vec<[u8; 16]> = ou::array_items(svc_uuids).into_iter().filter_map(cbuuid_128).collect();
    let mut found = Vec::new();
    if let Some(objs) = bluez_objects() {
        let st = CENTRALS.of(this);
        let mut g = ou::lock(&st);
        for (path, ifaces) in objs {
            let Some(dev) = ifaces.get(IF_DEVICE) else { continue };
            if dev.get("Connected").and_then(V::as_bool) != Some(true) {
                continue;
            }
            if !want.is_empty() {
                let dev_uuids: Vec<[u8; 16]> = dev
                    .get("UUIDs")
                    .map(V::as_strings)
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|s| parse_bt_uuid_bytes(s).map(|b| expand_128(&b)))
                    .collect();
                if !want.iter().any(|w| dev_uuids.contains(w)) {
                    continue;
                }
            }
            found.push(get_or_make_peripheral(&mut g, &path, dev));
        }
    }
    ou::ns_array(&found)
}

unsafe extern "C" fn cm_connect(this: u64, _sel: u64, periph: u64, _opts: u64) {
    let (del, q) = {
        let st = CENTRALS.of(this);
        let g = ou::lock(&st);
        (g.delegate, g.queue)
    };
    let path = {
        let Some(pst) = PERIPHS.peek(periph) else { return };
        let mut pg = ou::lock(&pst);
        pg.state = CB_PERIPH_CONNECTING;
        pg.path.clone()
    };
    ou::run_on(q, move || {
        let res = Bus::system()
            .ok_or_else(|| "system D-Bus unavailable".to_string())
            .and_then(|b| b.call(BLUEZ, &path, IF_DEVICE, "Connect", &[]));
        match res {
            Ok(_) => {
                if let Some(pst) = PERIPHS.peek(periph) {
                    ou::lock(&pst).state = CB_PERIPH_CONNECTED;
                }
                if ou::responds(del, "centralManager:didConnectPeripheral:") {
                    ou::send(del, "centralManager:didConnectPeripheral:", &[this, periph]);
                }
            }
            Err(msg) => {
                if let Some(pst) = PERIPHS.peek(periph) {
                    ou::lock(&pst).state = CB_PERIPH_DISCONNECTED;
                }
                if ou::responds(del, "centralManager:didFailToConnectPeripheral:error:") {
                    let err = ou::make_error("CBErrorDomain", 7, &msg);
                    ou::send(del, "centralManager:didFailToConnectPeripheral:error:", &[this, periph, err]);
                }
            }
        }
    });
}

unsafe extern "C" fn cm_cancel_conn(this: u64, _sel: u64, periph: u64) {
    let (del, q) = {
        let st = CENTRALS.of(this);
        let g = ou::lock(&st);
        (g.delegate, g.queue)
    };
    let path = {
        let Some(pst) = PERIPHS.peek(periph) else { return };
        let mut pg = ou::lock(&pst);
        pg.state = CB_PERIPH_DISCONNECTING;
        pg.path.clone()
    };
    ou::run_on(q, move || {
        if let Some(bus) = Bus::system() {
            let _ = bus.call(BLUEZ, &path, IF_DEVICE, "Disconnect", &[]);
        }
        if let Some(pst) = PERIPHS.peek(periph) {
            ou::lock(&pst).state = CB_PERIPH_DISCONNECTED;
        }
        if ou::responds(del, "centralManager:didDisconnectPeripheral:error:") {
            ou::send(del, "centralManager:didDisconnectPeripheral:error:", &[this, periph, 0]);
        }
    });
}

unsafe extern "C" fn cm_dealloc(this: u64, _sel: u64) {
    if let Some(st) = CENTRALS.remove(this) {
        let mut g = ou::lock(&st);
        for (_, p) in g.peripherals.drain() {
            ou::release(p);
        }
    }
}

// ------------------------------------------------------------------ CBPeripheral methods

unsafe extern "C" fn periph_id(this: u64, _sel: u64) -> u64 {
    let u = ou::lock(&PERIPHS.of(this)).uuid_str.clone();
    make_nsuuid(if u.is_empty() { "00000000-0000-4000-8000-000000000000" } else { &u })
}
unsafe extern "C" fn periph_name(this: u64, _sel: u64) -> u64 {
    let n = ou::lock(&PERIPHS.of(this)).name.clone();
    if n.is_empty() { 0 } else { ou::ns(&n) }
}
unsafe extern "C" fn periph_state(this: u64, _sel: u64) -> i64 {
    ou::lock(&PERIPHS.of(this)).state
}
unsafe extern "C" fn periph_delegate(this: u64, _sel: u64) -> u64 {
    ou::lock(&PERIPHS.of(this)).delegate
}
unsafe extern "C" fn periph_set_delegate(this: u64, _sel: u64, del: u64) {
    ou::lock(&PERIPHS.of(this)).delegate = del;
}
unsafe extern "C" fn periph_services(this: u64, _sel: u64) -> u64 {
    let svcs = ou::lock(&PERIPHS.of(this)).services.clone();
    ou::ns_array(&svcs)
}
unsafe extern "C" fn periph_can_write_no_resp(_this: u64, _sel: u64) -> u8 {
    1
}
unsafe extern "C" fn periph_max_write_len(this: u64, _sel: u64, ty: i64) -> usize {
    let path = ou::lock(&PERIPHS.of(this)).path.clone();
    if let (Some(objs), false) = (bluez_objects(), path.is_empty()) {
        let prefix = format!("{path}/");
        for (op, ifaces) in objs {
            if op.starts_with(&prefix) {
                if let Some(ch) = ifaces.get(IF_CHAR) {
                    if let Some(mtu) = ch.get("MTU").and_then(V::as_i64) {
                        return (mtu as usize).saturating_sub(3).max(20);
                    }
                }
            }
        }
    }
    if ty == 1 { 20 } else { 512 }
}

unsafe extern "C" fn periph_read_rssi(this: u64, _sel: u64) {
    let (path, del, q, fallback) = {
        let st = PERIPHS.of(this);
        let g = ou::lock(&st);
        (g.path.clone(), g.delegate, g.queue, g.rssi)
    };
    ou::run_on(q, move || {
        let rssi = Bus::system()
            .and_then(|b| b.get_property(BLUEZ, &path, IF_DEVICE, "RSSI").ok())
            .and_then(|v| v.as_i64())
            .unwrap_or(fallback);
        if ou::responds(del, "peripheral:didReadRSSI:error:") {
            ou::send(del, "peripheral:didReadRSSI:error:", &[this, ou::ns_num_i(rssi), 0]);
        }
    });
}

unsafe extern "C" fn periph_discover_services(this: u64, _sel: u64, want_arr: u64) {
    let want: Vec<[u8; 16]> = ou::array_items(want_arr).into_iter().filter_map(cbuuid_128).collect();
    let (dev_path, del, q) = {
        let st = PERIPHS.of(this);
        let g = ou::lock(&st);
        (g.path.clone(), g.delegate, g.queue)
    };
    ou::run_on(q, move || {
        let mut svcs = Vec::new();
        if let (Some(objs), false) = (bluez_objects(), dev_path.is_empty()) {
            let prefix = format!("{dev_path}/");
            for (op, ifaces) in objs {
                if !op.starts_with(&prefix) {
                    continue;
                }
                let Some(sp) = ifaces.get(IF_SERVICE) else { continue };
                if sp.get("Device").and_then(V::as_str) != Some(dev_path.as_str()) {
                    continue;
                }
                let Some(ustr) = sp.get("UUID").and_then(V::as_str) else { continue };
                let Some(ubytes) = parse_bt_uuid_bytes(ustr) else { continue };
                let full = expand_128(&ubytes);
                if !want.is_empty() && !want.contains(&full) {
                    continue;
                }
                let svc = ou::alloc_init("CBService");
                let cu = ou::retain(make_cbuuid_str(ustr));
                let primary = sp.get("Primary").and_then(V::as_bool).unwrap_or(true);
                {
                    let sst = SERVICES.of(svc);
                    let mut sg = ou::lock(&sst);
                    sg.path = op;
                    sg.uuid = cu;
                    sg.primary = primary;
                    sg.peripheral = this;
                }
                svcs.push(svc);
            }
        }
        if let Some(pst) = PERIPHS.peek(this) {
            let mut pg = ou::lock(&pst);
            for old in pg.services.drain(..) {
                ou::release(old);
            }
            pg.services = svcs;
        }
        if ou::responds(del, "peripheral:didDiscoverServices:") {
            ou::send(del, "peripheral:didDiscoverServices:", &[this, 0]);
        }
    });
}

unsafe extern "C" fn periph_discover_chars(this: u64, _sel: u64, want_arr: u64, service: u64) {
    let want: Vec<[u8; 16]> = ou::array_items(want_arr).into_iter().filter_map(cbuuid_128).collect();
    let svc_path = SERVICES.peek(service).map(|s| ou::lock(&s).path.clone()).unwrap_or_default();
    let (del, q) = {
        let st = PERIPHS.of(this);
        let g = ou::lock(&st);
        (g.delegate, g.queue)
    };
    ou::run_on(q, move || {
        let mut chars = Vec::new();
        if let (Some(objs), false) = (bluez_objects(), svc_path.is_empty()) {
            let prefix = format!("{svc_path}/");
            for (op, ifaces) in objs {
                if !op.starts_with(&prefix) {
                    continue;
                }
                let Some(cp) = ifaces.get(IF_CHAR) else { continue };
                if cp.get("Service").and_then(V::as_str) != Some(svc_path.as_str()) {
                    continue;
                }
                let Some(ustr) = cp.get("UUID").and_then(V::as_str) else { continue };
                let Some(ubytes) = parse_bt_uuid_bytes(ustr) else { continue };
                let full = expand_128(&ubytes);
                if !want.is_empty() && !want.contains(&full) {
                    continue;
                }
                let ch = ou::alloc_init("CBCharacteristic");
                let cu = ou::retain(make_cbuuid_str(ustr));
                let flags = cp.get("Flags").map(V::as_strings).unwrap_or_default();
                let notifying = cp.get("Notifying").and_then(V::as_bool).unwrap_or(false);
                let init_val = cp.get("Value").and_then(V::as_bytes).map(|b| ou::retain(ou::ns_data(&b))).unwrap_or(0);
                {
                    let cst = CHARS.of(ch);
                    let mut cg = ou::lock(&cst);
                    cg.path = op;
                    cg.uuid = cu;
                    cg.service = service;
                    cg.properties = flags_to_cb_properties(&flags);
                    cg.notifying = notifying;
                    cg.value = init_val;
                }
                chars.push(ch);
            }
        }
        if let Some(sst) = SERVICES.peek(service) {
            let mut sg = ou::lock(&sst);
            for old in sg.characteristics.drain(..) {
                ou::release(old);
            }
            sg.characteristics = chars;
        }
        if ou::responds(del, "peripheral:didDiscoverCharacteristicsForService:error:") {
            ou::send(del, "peripheral:didDiscoverCharacteristicsForService:error:", &[this, service, 0]);
        }
    });
}

unsafe extern "C" fn periph_read_char(this: u64, _sel: u64, ch: u64) {
    let ch_path = CHARS.peek(ch).map(|c| ou::lock(&c).path.clone()).unwrap_or_default();
    let (del, q) = {
        let st = PERIPHS.of(this);
        let g = ou::lock(&st);
        (g.delegate, g.queue)
    };
    ou::run_on(q, move || {
        let res = Bus::system()
            .ok_or_else(|| "system D-Bus unavailable".to_string())
            .and_then(|b| b.call(BLUEZ, &ch_path, IF_CHAR, "ReadValue", &[V::dict_sv(Vec::new())]))
            .and_then(|r| r.first().and_then(V::as_bytes).ok_or_else(|| "invalid ReadValue reply".into()));
        match res {
            Ok(bytes) => {
                let d = ou::retain(ou::ns_data(&bytes));
                if let Some(cst) = CHARS.peek(ch) {
                    let mut cg = ou::lock(&cst);
                    ou::release(cg.value);
                    cg.value = d;
                }
                if ou::responds(del, "peripheral:didUpdateValueForCharacteristic:error:") {
                    ou::send(del, "peripheral:didUpdateValueForCharacteristic:error:", &[this, ch, 0]);
                }
            }
            Err(msg) => {
                if ou::responds(del, "peripheral:didUpdateValueForCharacteristic:error:") {
                    let err = ou::make_error("CBATTErrorDomain", 1, &msg);
                    ou::send(del, "peripheral:didUpdateValueForCharacteristic:error:", &[this, ch, err]);
                }
            }
        }
    });
}

unsafe extern "C" fn periph_write_char(this: u64, _sel: u64, data: u64, ch: u64, write_type: i64) {
    let bytes = ou::data_bytes(data).unwrap_or_default();
    let ch_path = CHARS.peek(ch).map(|c| ou::lock(&c).path.clone()).unwrap_or_default();
    let (del, q) = {
        let st = PERIPHS.of(this);
        let g = ou::lock(&st);
        (g.delegate, g.queue)
    };
    ou::run_on(q, move || {
        let wtype = if write_type == 1 { "command" } else { "request" };
        let res = Bus::system()
            .ok_or_else(|| "system D-Bus unavailable".to_string())
            .and_then(|b| b.call(BLUEZ, &ch_path, IF_CHAR, "WriteValue", &[V::bytes(&bytes), V::dict_sv(vec![("type", V::s(wtype))])]));
        if write_type == 0 && ou::responds(del, "peripheral:didWriteValueForCharacteristic:error:") {
            let err = match res {
                Ok(_) => 0,
                Err(msg) => ou::make_error("CBATTErrorDomain", 3, &msg),
            };
            ou::send(del, "peripheral:didWriteValueForCharacteristic:error:", &[this, ch, err]);
        }
    });
}

unsafe extern "C" fn periph_set_notify(this: u64, _sel: u64, enabled: u8, ch: u64) {
    let ch_path = CHARS.peek(ch).map(|c| ou::lock(&c).path.clone()).unwrap_or_default();
    let (del, q) = {
        let st = PERIPHS.of(this);
        let g = ou::lock(&st);
        (g.delegate, g.queue)
    };
    ou::run_on(q, move || {
        let member = if enabled != 0 { "StartNotify" } else { "StopNotify" };
        let res = Bus::system()
            .ok_or_else(|| "system D-Bus unavailable".to_string())
            .and_then(|b| b.call(BLUEZ, &ch_path, IF_CHAR, member, &[]));
        let err = match res {
            Ok(_) => {
                if let Some(cst) = CHARS.peek(ch) {
                    ou::lock(&cst).notifying = enabled != 0;
                }
                0
            }
            Err(msg) => ou::make_error("CBATTErrorDomain", 6, &msg),
        };
        if ou::responds(del, "peripheral:didUpdateNotificationStateForCharacteristic:error:") {
            ou::send(del, "peripheral:didUpdateNotificationStateForCharacteristic:error:", &[this, ch, err]);
        }
    });
}

unsafe extern "C" fn periph_discover_descs(this: u64, _sel: u64, ch: u64) {
    let ch_path = CHARS.peek(ch).map(|c| ou::lock(&c).path.clone()).unwrap_or_default();
    let (del, q) = {
        let st = PERIPHS.of(this);
        let g = ou::lock(&st);
        (g.delegate, g.queue)
    };
    ou::run_on(q, move || {
        let mut descs = Vec::new();
        if let (Some(objs), false) = (bluez_objects(), ch_path.is_empty()) {
            let prefix = format!("{ch_path}/");
            for (op, ifaces) in objs {
                if !op.starts_with(&prefix) {
                    continue;
                }
                let Some(dp) = ifaces.get(IF_DESC) else { continue };
                let Some(ustr) = dp.get("UUID").and_then(V::as_str) else { continue };
                let d = ou::alloc_init("CBDescriptor");
                let cu = ou::retain(make_cbuuid_str(ustr));
                {
                    let dst = DESCS.of(d);
                    let mut dg = ou::lock(&dst);
                    dg.path = op;
                    dg.uuid = cu;
                    dg.characteristic = ch;
                }
                descs.push(d);
            }
        }
        if let Some(cst) = CHARS.peek(ch) {
            let mut cg = ou::lock(&cst);
            for old in cg.descriptors.drain(..) {
                ou::release(old);
            }
            cg.descriptors = descs;
        }
        if ou::responds(del, "peripheral:didDiscoverDescriptorsForCharacteristic:error:") {
            ou::send(del, "peripheral:didDiscoverDescriptorsForCharacteristic:error:", &[this, ch, 0]);
        }
    });
}

unsafe extern "C" fn periph_dealloc(this: u64, _sel: u64) {
    if let Some(st) = PERIPHS.remove(this) {
        let mut g = ou::lock(&st);
        for s in g.services.drain(..) {
            ou::release(s);
        }
    }
}

// ------------------------------------------------------------------ CBService / CBCharacteristic / CBDescriptor

unsafe extern "C" fn svc_init_mut(this: u64, _sel: u64, uuid: u64, primary: u8) -> u64 {
    let st = SERVICES.of(this);
    let mut g = ou::lock(&st);
    g.uuid = ou::retain(uuid);
    g.primary = primary != 0;
    this
}
unsafe extern "C" fn svc_uuid(this: u64, _sel: u64) -> u64 {
    ou::lock(&SERVICES.of(this)).uuid
}
unsafe extern "C" fn svc_is_primary(this: u64, _sel: u64) -> u8 {
    u8::from(ou::lock(&SERVICES.of(this)).primary)
}
unsafe extern "C" fn svc_peripheral(this: u64, _sel: u64) -> u64 {
    ou::lock(&SERVICES.of(this)).peripheral
}
unsafe extern "C" fn svc_chars(this: u64, _sel: u64) -> u64 {
    let c = ou::lock(&SERVICES.of(this)).characteristics.clone();
    ou::ns_array(&c)
}
unsafe extern "C" fn svc_set_chars(this: u64, _sel: u64, arr: u64) {
    let items: Vec<u64> = ou::array_items(arr).into_iter().map(ou::retain).collect();
    let st = SERVICES.of(this);
    let mut g = ou::lock(&st);
    for old in g.characteristics.drain(..) {
        ou::release(old);
    }
    g.characteristics = items;
}
unsafe extern "C" fn svc_included(this: u64, _sel: u64) -> u64 {
    let c = ou::lock(&SERVICES.of(this)).included.clone();
    ou::ns_array(&c)
}
unsafe extern "C" fn svc_dealloc(this: u64, _sel: u64) {
    if let Some(st) = SERVICES.remove(this) {
        let mut g = ou::lock(&st);
        ou::release(g.uuid);
        for c in g.characteristics.drain(..) {
            ou::release(c);
        }
    }
}

unsafe extern "C" fn chr_init_mut(this: u64, _sel: u64, uuid: u64, props: u64, val: u64, _perms: u64) -> u64 {
    let st = CHARS.of(this);
    let mut g = ou::lock(&st);
    g.uuid = ou::retain(uuid);
    g.properties = props;
    g.value = ou::retain(val);
    this
}
unsafe extern "C" fn chr_uuid(this: u64, _sel: u64) -> u64 {
    ou::lock(&CHARS.of(this)).uuid
}
unsafe extern "C" fn chr_service(this: u64, _sel: u64) -> u64 {
    ou::lock(&CHARS.of(this)).service
}
unsafe extern "C" fn chr_properties(this: u64, _sel: u64) -> u64 {
    ou::lock(&CHARS.of(this)).properties
}
unsafe extern "C" fn chr_value(this: u64, _sel: u64) -> u64 {
    ou::lock(&CHARS.of(this)).value
}
unsafe extern "C" fn chr_is_notifying(this: u64, _sel: u64) -> u8 {
    u8::from(ou::lock(&CHARS.of(this)).notifying)
}
unsafe extern "C" fn chr_descs(this: u64, _sel: u64) -> u64 {
    let d = ou::lock(&CHARS.of(this)).descriptors.clone();
    ou::ns_array(&d)
}
unsafe extern "C" fn chr_dealloc(this: u64, _sel: u64) {
    if let Some(st) = CHARS.remove(this) {
        let mut g = ou::lock(&st);
        ou::release(g.uuid);
        ou::release(g.value);
        for d in g.descriptors.drain(..) {
            ou::release(d);
        }
    }
}

unsafe extern "C" fn dsc_uuid(this: u64, _sel: u64) -> u64 {
    ou::lock(&DESCS.of(this)).uuid
}
unsafe extern "C" fn dsc_char(this: u64, _sel: u64) -> u64 {
    ou::lock(&DESCS.of(this)).characteristic
}
unsafe extern "C" fn dsc_value(this: u64, _sel: u64) -> u64 {
    ou::lock(&DESCS.of(this)).value
}
unsafe extern "C" fn dsc_dealloc(this: u64, _sel: u64) {
    if let Some(st) = DESCS.remove(this) {
        let g = ou::lock(&st);
        ou::release(g.uuid);
        ou::release(g.value);
    }
}

// ------------------------------------------------------------------ CBPeripheralManager & IOBluetooth

#[derive(Default)]
struct PeriphMgrState {
    delegate: u64,
    queue: u64,
    advertising: bool,
    services: Vec<u64>,
}
static PMGRS: States<PeriphMgrState> = States::new();

unsafe extern "C" fn pm_init(this: u64, _sel: u64) -> u64 {
    pm_init_opts(this, 0, 0, 0, 0)
}
unsafe extern "C" fn pm_init_dq(this: u64, _sel: u64, del: u64, q: u64) -> u64 {
    pm_init_opts(this, 0, del, q, 0)
}
unsafe extern "C" fn pm_init_opts(this: u64, _sel: u64, del: u64, q: u64, _opts: u64) -> u64 {
    {
        let st = PMGRS.of(this);
        let mut g = ou::lock(&st);
        g.delegate = del;
        g.queue = q;
    }
    if ou::responds(del, "peripheralManagerDidUpdateState:") {
        ou::run_on(q, move || {
            ou::send(del, "peripheralManagerDidUpdateState:", &[this]);
        });
    }
    this
}
unsafe extern "C" fn pm_state(_this: u64, _sel: u64) -> i64 {
    current_manager_state()
}
unsafe extern "C" fn pm_delegate(this: u64, _sel: u64) -> u64 {
    ou::lock(&PMGRS.of(this)).delegate
}
unsafe extern "C" fn pm_set_delegate(this: u64, _sel: u64, del: u64) {
    let q = {
        let st = PMGRS.of(this);
        let mut g = ou::lock(&st);
        g.delegate = del;
        g.queue
    };
    if ou::responds(del, "peripheralManagerDidUpdateState:") {
        ou::run_on(q, move || {
            ou::send(del, "peripheralManagerDidUpdateState:", &[this]);
        });
    }
}
unsafe extern "C" fn pm_is_advertising(this: u64, _sel: u64) -> u8 {
    u8::from(ou::lock(&PMGRS.of(this)).advertising)
}
unsafe extern "C" fn pm_add_service(this: u64, _sel: u64, svc: u64) {
    let (del, q) = {
        let st = PMGRS.of(this);
        let mut g = ou::lock(&st);
        g.services.push(ou::retain(svc));
        (g.delegate, g.queue)
    };
    if ou::responds(del, "peripheralManager:didAddService:error:") {
        ou::run_on(q, move || {
            ou::send(del, "peripheralManager:didAddService:error:", &[this, svc, 0]);
        });
    }
}

// IOBluetooth classic queries over BlueZ
#[derive(Default)]
struct IoBtDevState {
    address: String,
    name: String,
    connected: bool,
    paired: bool,
}
static IOBT_DEVS: States<IoBtDevState> = States::new();

unsafe extern "C" fn iobt_default_ctrl(_cls: u64, _sel: u64) -> u64 {
    primary_adapter().map(|_| ou::new_inst("IOBluetoothHostController")).unwrap_or(0)
}
unsafe extern "C" fn iobt_power_state(_this: u64, _sel: u64) -> u32 {
    match primary_adapter() {
        Some((_, true)) => 1,
        _ => 0,
    }
}
unsafe extern "C" fn iobt_ctrl_addr(_this: u64, _sel: u64) -> u64 {
    if let (Some((ap, _)), Some(bus)) = (primary_adapter(), Bus::system()) {
        if let Ok(a) = bus.get_property(BLUEZ, &ap, IF_ADAPTER, "Address") {
            if let Some(s) = a.as_str() {
                return ou::ns(s);
            }
        }
    }
    ou::ns("00-00-00-00-00-00")
}
unsafe extern "C" fn iobt_paired_devices(_cls: u64, _sel: u64) -> u64 {
    let mut out = Vec::new();
    if let Some(objs) = bluez_objects() {
        for (_, ifaces) in objs {
            let Some(dev) = ifaces.get(IF_DEVICE) else { continue };
            if dev.get("Paired").and_then(V::as_bool) != Some(true) {
                continue;
            }
            let o = ou::new_inst("IOBluetoothDevice");
            let st = IOBT_DEVS.of(o);
            let mut g = ou::lock(&st);
            g.address = dev.get("Address").and_then(V::as_str).unwrap_or("").to_string();
            g.name = dev
                .get("Name")
                .and_then(V::as_str)
                .or_else(|| dev.get("Alias").and_then(V::as_str))
                .unwrap_or("")
                .to_string();
            g.connected = dev.get("Connected").and_then(V::as_bool).unwrap_or(false);
            g.paired = true;
            out.push(o);
        }
    }
    ou::ns_array(&out)
}
unsafe extern "C" fn iobt_dev_name(this: u64, _sel: u64) -> u64 {
    ou::ns(&ou::lock(&IOBT_DEVS.of(this)).name)
}
unsafe extern "C" fn iobt_dev_addr(this: u64, _sel: u64) -> u64 {
    ou::ns(&ou::lock(&IOBT_DEVS.of(this)).address)
}
unsafe extern "C" fn iobt_dev_conn(this: u64, _sel: u64) -> u8 {
    u8::from(ou::lock(&IOBT_DEVS.of(this)).connected)
}
unsafe extern "C" fn iobt_dev_paired(this: u64, _sel: u64) -> u8 {
    u8::from(ou::lock(&IOBT_DEVS.of(this)).paired)
}

extern "C" fn io_bluetooth_set_power(state: i32) {
    if let (Some((ap, _)), Some(bus)) = (primary_adapter(), Bus::system()) {
        let _ = bus.set_property(BLUEZ, &ap, IF_ADAPTER, "Powered", V::Bool(state != 0));
    }
}

pub fn register() {
    ou::def_class(
        "CBUUID",
        "NSObject",
        &[
            ("UUIDWithString:", uuid_with_str as *const (), "@@:@", true),
            ("UUIDWithData:", uuid_with_data as *const (), "@@:@", true),
            ("UUIDWithNSUUID:", uuid_with_nsuuid as *const (), "@@:@", true),
            ("UUIDWithCFUUID:", uuid_with_cfuuid as *const (), "@@:^v", true),
            ("data", uuid_data as *const (), "@@:", false),
            ("UUIDString", uuid_string as *const (), "@@:", false),
            ("description", uuid_string as *const (), "@@:", false),
            ("isEqual:", uuid_is_equal as *const (), "c@:@", false),
            ("hash", uuid_hash as *const (), "Q@:", false),
            ("copyWithZone:", uuid_copy_zone as *const (), "@@:^v", false),
            ("dealloc", uuid_dealloc as *const (), "v@:", false),
        ],
    );

    ou::def_class(
        "CBManager",
        "NSObject",
        &[
            ("authorization", mgr_authorization as *const (), "q@:", true),
            ("authorization", mgr_authorization as *const (), "q@:", false),
        ],
    );

    ou::def_class(
        "CBCentralManager",
        "CBManager",
        &[
            ("init", cm_init as *const (), "@@:", false),
            ("initWithDelegate:queue:", cm_init_dq as *const (), "@@:@@", false),
            ("initWithDelegate:queue:options:", cm_init_opts as *const (), "@@:@@@", false),
            ("state", cm_state as *const (), "q@:", false),
            ("delegate", cm_delegate as *const (), "@@:", false),
            ("setDelegate:", cm_set_delegate as *const (), "v@:@", false),
            ("isScanning", cm_is_scanning as *const (), "c@:", false),
            ("scanForPeripheralsWithServices:options:", cm_scan as *const (), "v@:@@", false),
            ("stopScan", cm_stop_scan as *const (), "v@:", false),
            ("retrievePeripheralsWithIdentifiers:", cm_retrieve_with_ids as *const (), "@@:@", false),
            ("retrieveConnectedPeripheralsWithServices:", cm_retrieve_connected as *const (), "@@:@", false),
            ("connectPeripheral:options:", cm_connect as *const (), "v@:@@", false),
            ("cancelPeripheralConnection:", cm_cancel_conn as *const (), "v@:@", false),
            ("dealloc", cm_dealloc as *const (), "v@:", false),
        ],
    );

    ou::def_class("CBPeer", "NSObject", &[("identifier", periph_id as *const (), "@@:", false)]);

    ou::def_class(
        "CBPeripheral",
        "CBPeer",
        &[
            ("name", periph_name as *const (), "@@:", false),
            ("state", periph_state as *const (), "q@:", false),
            ("delegate", periph_delegate as *const (), "@@:", false),
            ("setDelegate:", periph_set_delegate as *const (), "v@:@", false),
            ("services", periph_services as *const (), "@@:", false),
            ("canSendWriteWithoutResponse", periph_can_write_no_resp as *const (), "c@:", false),
            ("maximumWriteValueLengthForType:", periph_max_write_len as *const (), "Q@:q", false),
            ("readRSSI", periph_read_rssi as *const (), "v@:", false),
            ("discoverServices:", periph_discover_services as *const (), "v@:@", false),
            ("discoverCharacteristics:forService:", periph_discover_chars as *const (), "v@:@@", false),
            ("readValueForCharacteristic:", periph_read_char as *const (), "v@:@", false),
            ("writeValue:forCharacteristic:type:", periph_write_char as *const (), "v@:@@q", false),
            ("setNotifyValue:forCharacteristic:", periph_set_notify as *const (), "v@:c@", false),
            ("discoverDescriptorsForCharacteristic:", periph_discover_descs as *const (), "v@:@", false),
            ("dealloc", periph_dealloc as *const (), "v@:", false),
        ],
    );

    ou::def_class("CBAttribute", "NSObject", &[]);

    ou::def_class(
        "CBService",
        "CBAttribute",
        &[
            ("UUID", svc_uuid as *const (), "@@:", false),
            ("isPrimary", svc_is_primary as *const (), "c@:", false),
            ("peripheral", svc_peripheral as *const (), "@@:", false),
            ("characteristics", svc_chars as *const (), "@@:", false),
            ("includedServices", svc_included as *const (), "@@:", false),
            ("dealloc", svc_dealloc as *const (), "v@:", false),
        ],
    );
    ou::def_class(
        "CBMutableService",
        "CBService",
        &[
            ("initWithType:primary:", svc_init_mut as *const (), "@@:@c", false),
            ("setCharacteristics:", svc_set_chars as *const (), "v@:@", false),
        ],
    );

    ou::def_class(
        "CBCharacteristic",
        "CBAttribute",
        &[
            ("UUID", chr_uuid as *const (), "@@:", false),
            ("service", chr_service as *const (), "@@:", false),
            ("properties", chr_properties as *const (), "Q@:", false),
            ("value", chr_value as *const (), "@@:", false),
            ("isNotifying", chr_is_notifying as *const (), "c@:", false),
            ("descriptors", chr_descs as *const (), "@@:", false),
            ("dealloc", chr_dealloc as *const (), "v@:", false),
        ],
    );
    ou::def_class(
        "CBMutableCharacteristic",
        "CBCharacteristic",
        &[(
            "initWithType:properties:value:permissions:",
            chr_init_mut as *const (),
            "@@:@Q@Q",
            false,
        )],
    );

    ou::def_class(
        "CBDescriptor",
        "CBAttribute",
        &[
            ("UUID", dsc_uuid as *const (), "@@:", false),
            ("characteristic", dsc_char as *const (), "@@:", false),
            ("value", dsc_value as *const (), "@@:", false),
            ("dealloc", dsc_dealloc as *const (), "v@:", false),
        ],
    );
    ou::def_class("CBMutableDescriptor", "CBDescriptor", &[]);

    ou::def_class(
        "CBPeripheralManager",
        "CBManager",
        &[
            ("init", pm_init as *const (), "@@:", false),
            ("initWithDelegate:queue:", pm_init_dq as *const (), "@@:@@", false),
            ("initWithDelegate:queue:options:", pm_init_opts as *const (), "@@:@@@", false),
            ("state", pm_state as *const (), "q@:", false),
            ("delegate", pm_delegate as *const (), "@@:", false),
            ("setDelegate:", pm_set_delegate as *const (), "v@:@", false),
            ("isAdvertising", pm_is_advertising as *const (), "c@:", false),
            ("addService:", pm_add_service as *const (), "v@:@", false),
        ],
    );

    ou::def_class(
        "IOBluetoothHostController",
        "NSObject",
        &[
            ("defaultController", iobt_default_ctrl as *const (), "@@:", true),
            ("powerState", iobt_power_state as *const (), "I@:", false),
            ("addressAsString", iobt_ctrl_addr as *const (), "@@:", false),
        ],
    );
    ou::def_class(
        "IOBluetoothDevice",
        "NSObject",
        &[
            ("pairedDevices", iobt_paired_devices as *const (), "@@:", true),
            ("name", iobt_dev_name as *const (), "@@:", false),
            ("addressString", iobt_dev_addr as *const (), "@@:", false),
            ("isConnected", iobt_dev_conn as *const (), "c@:", false),
            ("isPaired", iobt_dev_paired as *const (), "c@:", false),
        ],
    );
    ou::def_class("IOBluetoothDeviceInquiry", "NSObject", &[]);
    ou::def_class("IOBluetoothL2CAPChannel", "NSObject", &[]);
    ou::def_class("IOBluetoothRFCOMMChannel", "NSObject", &[]);
}

pub fn resolve(name: &str) -> Option<u64> {
    let n = name.strip_prefix('_').unwrap_or(name);
    if n == "IOBluetoothPreferenceSetControllerPowerState" {
        return Some(io_bluetooth_set_power as *const () as u64);
    }
    let s = match n {
        "CBErrorDomain" => "CBErrorDomain",
        "CBATTErrorDomain" => "CBATTErrorDomain",
        "CBAdvertisementDataLocalNameKey" => "kCBAdvDataLocalName",
        "CBAdvertisementDataManufacturerDataKey" => "kCBAdvDataManufacturerData",
        "CBAdvertisementDataServiceDataKey" => "kCBAdvDataServiceData",
        "CBAdvertisementDataServiceUUIDsKey" => "kCBAdvDataServiceUUIDs",
        "CBAdvertisementDataOverflowServiceUUIDsKey" => "kCBAdvDataOverflowServiceUUIDs",
        "CBAdvertisementDataTxPowerLevelKey" => "kCBAdvDataTxPowerLevel",
        "CBAdvertisementDataIsConnectable" => "kCBAdvDataIsConnectable",
        "CBAdvertisementDataSolicitedServiceUUIDsKey" => "kCBAdvDataSolicitedServiceUUIDs",
        "CBCentralManagerOptionShowPowerAlertKey" => "kCBInitOptionShowPowerAlert",
        "CBCentralManagerOptionRestoreIdentifierKey" => "kCBInitOptionRestoreIdentifier",
        "CBCentralManagerScanOptionAllowDuplicatesKey" => "kCBScanOptionAllowDuplicates",
        "CBCentralManagerScanOptionSolicitedServiceUUIDsKey" => "kCBScanOptionSolicitedServiceUUIDs",
        "CBConnectPeripheralOptionNotifyOnConnectionKey" => "kCBConnectOptionNotifyOnConnection",
        "CBConnectPeripheralOptionNotifyOnDisconnectionKey" => "kCBConnectOptionNotifyOnDisconnection",
        "CBConnectPeripheralOptionNotifyOnNotificationKey" => "kCBConnectOptionNotifyOnNotification",
        _ => return None,
    };
    Some(constant_str(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cbuuid_parses_16_32_128_bit_uuids_and_compares_against_bluetooth_base() {
        crate::frameworks::foundation::ensure();
        register();
        let c = ou::cls("CBUUID");
        assert_ne!(c, 0);
        let short = ou::send(c, "UUIDWithString:", &[ou::ns("180d")]);
        let full = ou::send(c, "UUIDWithString:", &[ou::ns("0000180D-0000-1000-8000-00805F9B34FB")]);
        assert_ne!(short, 0);
        assert_ne!(full, 0);
        assert_eq!(ou::text(ou::send(short, "UUIDString", &[])), "180D");
        assert_eq!(
            ou::text(ou::send(full, "UUIDString", &[])),
            "0000180D-0000-1000-8000-00805F9B34FB"
        );
        // 16-bit 0x180D equals its 128-bit Bluetooth Base expansion.
        assert_eq!(ou::send(short, "isEqual:", &[full]) & 0xff, 1);
        assert_eq!(ou::send(short, "hash", &[]), ou::send(full, "hash", &[]));
    }

    #[test]
    fn bluez_advertisement_and_central_manager_state_work_read_only() {
        crate::frameworks::foundation::ensure();
        register();
        // Verify BlueZ Device1 -> CoreBluetooth advertisementData conversion.
        let mfg = V::Array(
            "{qv}".into(),
            vec![V::Entry(Box::new(V::U16(0x004c)), Box::new(V::var(V::bytes(&[0x02, 0x15]))))],
        );
        let dev = V::dict_sv(vec![
            ("Name", V::s("Obuntu Headphones")),
            ("UUIDs", V::strs(&["0000110b-0000-1000-8000-00805f9b34fb".into()])),
            ("ManufacturerData", mfg),
            ("TxPower", V::I16(-8)),
        ]);
        let adv = build_adv_dict_from_device(&dev);
        assert_eq!(ou::text(ou::dict_get(adv, "kCBAdvDataLocalName")), "Obuntu Headphones");
        assert_eq!(ou::num_i64(ou::dict_get(adv, "kCBAdvDataTxPowerLevel")), Some(-8));
        assert_eq!(
            ou::data_bytes(ou::dict_get(adv, "kCBAdvDataManufacturerData")),
            Some(vec![0x4c, 0x00, 0x02, 0x15])
        );
        assert_eq!(
            flags_to_cb_properties(&["read".into(), "write".into(), "notify".into()]),
            0x02 | 0x08 | 0x10
        );

        // Read-only query of live BlueZ state over system D-Bus (never toggles power or scans).
        let cm = ou::alloc_init("CBCentralManager");
        assert_ne!(cm, 0);
        let st = ou::send(cm, "state", &[]) as i64;
        assert!(
            matches!(st, CB_STATE_UNSUPPORTED | CB_STATE_POWERED_OFF | CB_STATE_POWERED_ON),
            "unexpected CBCentralManager state {st}"
        );
        let connected = ou::send(cm, "retrieveConnectedPeripheralsWithServices:", &[ou::ns_array(&[])]);
        assert_ne!(connected, 0);
        ou::release(cm);
    }
}
