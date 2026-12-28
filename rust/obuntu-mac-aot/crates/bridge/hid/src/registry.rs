//! `IOKit`'s registry: the devices of this computer, what is known of them, and word of those
//! that come and go. It is made from what the kernel tells in `/sys`.
//!
//! Not provided: talking to a driver (`IOServiceOpen`), and the plug-ins for USB devices.

use obuntu_abi_darwin::cf_extra::host_gpu_pci_info;
use obuntu_abi_darwin::power;
use obuntu_abi_foundation::support::*;
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_int, c_void, CStr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

const DONE: i32 = 0;
const BAD_ARGUMENT: i32 = 0xe000_02c2_u32 as i32;
const NO_DEVICE: i32 = 0xe000_02c0_u32 as i32;
const UNSUPPORTED: i32 = 0xe000_02c7_u32 as i32;
const NOT_ALLOWED: i32 = 0xe000_02c1_u32 as i32;
/// What Mach says of a name that nothing has.
const NOBODY: i32 = 0x1000_0003;

#[derive(Clone, Debug, PartialEq)]
enum Prop {
    Text(String),
    Number(i64),
    Data(Vec<u8>),
    Yes(bool),
}
use Prop::*;
#[derive(Debug, PartialEq)]
struct Node {
    id: u64,
    /// Its own class, and those that one is a kind of.
    classes: &'static [&'static str],
    name: String,
    /// The place in `/sys`, or a word for what has none.
    at: String,
    parent: Option<String>,
    props: Vec<(&'static str, Prop)>,
}
impl Node {
    fn get(&self, k: &str) -> Option<&Prop> {
        self.props.iter().find(|p| p.0 == k).map(|p| &p.1)
    }
}
const ROOT: &str = "root";
const COMPUTER: &[&str] = &["IOPlatformExpertDevice", "IOService", "IORegistryEntry"];
const POWER: &[&str] = &["IOPMrootDomain", "IOService", "IORegistryEntry"];
const BATTERY: &[&str] = &["AppleSmartBattery", "IOPMPowerSource", "IOService", "IORegistryEntry"];
const PCI: &[&str] = &["IOPCIDevice", "IOService", "IORegistryEntry"];
const GPU: &[&str] = &["IOAccelerator", "IOService", "IORegistryEntry"];
const USB: &[&str] = &["IOUSBHostDevice", "IOUSBDevice", "IOUSBNub", "IOService", "IORegistryEntry"];
const USB_PART: &[&str] = &["IOUSBHostInterface", "IOUSBInterface", "IOUSBNub", "IOService", "IORegistryEntry"];
const NETWORK_CARD: &[&str] = &["IOEthernetController", "IONetworkController", "IOService", "IORegistryEntry"];
const NETWORK: &[&str] = &["IOEthernetInterface", "IONetworkInterface", "IOService", "IORegistryEntry"];
const WIRELESS: &[&str] = &["IO80211Interface", "IOEthernetInterface", "IONetworkInterface", "IOService", "IORegistryEntry"];
const DISK: &[&str] = &["IOMedia", "IOStorage", "IOService", "IORegistryEntry"];
const SERIAL: &[&str] = &["IOSerialBSDClient", "IOService", "IORegistryEntry"];

// ---------------------------------------------------------------- What there is

fn text_of(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}
fn hex(p: &Path) -> Option<u32> {
    u32::from_str_radix(text_of(p)?.trim_start_matches("0x"), 16).ok()
}
fn number(p: &Path) -> Option<i64> {
    text_of(p)?.parse().ok()
}
fn id_of(at: &str, class: &str) -> u64 {
    let h = at.bytes().chain(class.bytes()).fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
    0x1_0000_0000 | h >> 32
}
fn words(n: u32) -> Prop {
    Data(n.to_le_bytes().to_vec())
}
fn ended(s: &str) -> Prop {
    Data([s.as_bytes(), &[0]].concat())
}
struct Reading<'a> {
    sys: &'a Path,
    all: Vec<Node>,
}
impl Reading<'_> {
    fn add(&mut self, classes: &'static [&'static str], at: &str, name: &str, parent: Option<String>, mut props: Vec<(&'static str, Prop)>) {
        props.push(("IOClass", Text(classes[0].into())));
        self.all.push(Node { id: id_of(at, classes[0]), classes, name: name.into(), at: at.into(), parent, props });
    }
    fn folder(&self, of: &str) -> Vec<(String, PathBuf)> {
        let mut all: Vec<_> = std::fs::read_dir(self.sys.join(of)).into_iter().flatten().flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path())).collect();
        all.sort();
        all
    }
    /// Where a thing really is.
    fn place(&self, p: &Path) -> Option<String> {
        Some(std::fs::canonicalize(p).ok()?.to_string_lossy().into_owned())
    }
    /// The nearest thing above that is known.
    fn above(&self, at: &str) -> Option<String> {
        let mut p = Path::new(at).parent();
        while let Some(x) = p {
            let x = x.to_string_lossy();
            if self.all.iter().any(|n| n.at == x) {
                return Some(x.into_owned());
            }
            p = p.and_then(Path::parent);
        }
        Some(ROOT.into())
    }
    fn computer(&mut self) {
        let dmi = |k: &str| text_of(&self.sys.join("class/dmi/id").join(k));
        let model = dmi("product_name").unwrap_or_else(|| "Computer".into());
        let id = std::fs::read_to_string("/etc/machine-id").unwrap_or_default();
        let id: String = id.trim().chars().filter(char::is_ascii_hexdigit).chain(std::iter::repeat('0')).take(32).collect();
        let part = |a: usize, b: usize| &id[a..b];
        let props = vec![
            ("IOPlatformUUID", Text(format!("{}-{}-{}-{}-{}", part(0, 8), part(8, 12), part(12, 16), part(16, 20), part(20, 32)).to_uppercase())),
            ("IOPlatformSerialNumber", Text(format!("OBU{}", part(0, 9).to_uppercase()))),
            ("model", ended(&model)),
            ("manufacturer", ended(&dmi("sys_vendor").unwrap_or_default())),
        ];
        self.add(COMPUTER, ROOT, &model, None, props);
        let lid = std::fs::read_dir("/proc/acpi/button/lid").into_iter().flatten().flatten().find_map(|e| text_of(&e.path().join("state")));
        let mut props = vec![("IOSleepSupported", Yes(true))];
        if let Some(l) = lid {
            props.extend([("AppleClamshellState", Yes(l.ends_with("closed"))), ("AppleClamshellCausesSleep", Yes(true))]);
        }
        self.add(POWER, "power", "IOPMrootDomain", Some(ROOT.into()), props);
    }
    fn batteries(&mut self, p: &power::Power) {
        for (i, b) in p.batteries.iter().enumerate().filter(|b| !b.1.ups) {
            let props = vec![
                ("BatteryInstalled", Yes(true)),
                ("ExternalConnected", Yes(p.mains)),
                ("IsCharging", Yes(b.charging)),
                ("FullyCharged", Yes(b.charged)),
                ("CurrentCapacity", Number(b.percent)),
                ("MaxCapacity", Number(100)),
                ("AppleRawCurrentCapacity", Number(b.now)),
                ("AppleRawMaxCapacity", Number(b.full)),
                ("DesignCapacity", Number(b.design)),
                ("CycleCount", Number(b.cycles)),
                ("Voltage", Number(b.voltage)),
                ("Amperage", Number(b.current)),
                ("BatterySerialNumber", Text(b.serial.clone())),
            ];
            self.add(BATTERY, &format!("battery{i}"), "AppleSmartBattery", Some("power".into()), props);
        }
    }
    fn pci(&mut self) {
        // Those nearer the processor come first, as their places are shorter.
        let mut all: Vec<_> = self.folder("bus/pci/devices").into_iter().filter_map(|(n, p)| Some((self.place(&p)?, n, p))).collect();
        all.sort_by_key(|a| (a.0.len(), a.0.clone()));
        for (at, name, p) in all {
            let get = |k: &str| hex(&p.join(k)).unwrap_or(0);
            let (mut vendor, mut device, class) = (get("vendor"), get("device"), get("class"));
            let is_screen = class >> 16 == 3;
            let mut props = Vec::new();
            if is_screen {
                // As the rest of the engine tells of the graphics.
                let g = host_gpu_pci_info();
                if vendor == g.vendor_id || vendor == 0x10de {
                    (vendor, device) = (g.vendor_id, g.device_id);
                    props.push(("model", ended(&g.model)));
                }
            }
            props.extend([
                ("vendor-id", words(vendor)),
                ("device-id", words(device)),
                ("class-code", words(class)),
                ("subsystem-vendor-id", words(get("subsystem_vendor"))),
                ("subsystem-id", words(get("subsystem_device"))),
                ("revision-id", words(get("revision"))),
                ("IOName", Text(format!("pci{vendor:x},{device:x}"))),
                ("pcidebug", Text(name.trim_start_matches("0000:").into())),
            ]);
            let parent = self.above(&at);
            self.add(PCI, &at, &format!("pci{vendor:x},{device:x}"), parent, props);
            if is_screen {
                let g = format!("{at}#accelerator");
                self.add(GPU, &g, "IOAccelerator", Some(at), vec![("IOAcceleratorFamily", Yes(true))]);
            }
        }
        // The one that apps draw with has the number Metal says for it.
        const METALS: u64 = 0x1000_0001;
        let g = host_gpu_pci_info();
        if !self.all.iter().any(|n| n.classes == GPU) {
            // Graphics that are not on this bus are there all the same.
            self.add(PCI, "graphics", "display", Some(ROOT.into()), vec![("vendor-id", words(g.vendor_id)), ("device-id", words(g.device_id)), ("class-code", words(g.class_code)), ("model", ended(&g.model))]);
            self.add(GPU, "graphics#accelerator", "IOAccelerator", Some("graphics".into()), vec![("IOAcceleratorFamily", Yes(true))]);
        }
        let used = self.all.iter().position(|n| n.classes == PCI && n.get("vendor-id") == Some(&words(g.vendor_id)) && n.get("device-id") == Some(&words(g.device_id)));
        let used = used.map(|i| format!("{}#accelerator", self.all[i].at));
        if let Some(n) = self.all.iter_mut().find(|n| n.classes == GPU && used.as_ref().is_none_or(|u| *u == n.at)) {
            n.id = METALS;
        }
    }
    fn usb(&mut self) {
        let mut all: Vec<_> = self.folder("bus/usb/devices").into_iter().filter_map(|(n, p)| Some((self.place(&p)?, n, p))).collect();
        all.sort_by_key(|a| (a.0.len(), a.0.clone()));
        for (at, name, p) in all {
            let parent = self.above(&at);
            let n = |k: &str| number(&p.join(k)).unwrap_or(0);
            let h = |k: &str| hex(&p.join(k)).unwrap_or(0) as i64;
            if name.contains(':') {
                let props = vec![
                    ("bInterfaceNumber", Number(h("bInterfaceNumber"))),
                    ("bInterfaceClass", Number(h("bInterfaceClass"))),
                    ("bInterfaceSubClass", Number(h("bInterfaceSubClass"))),
                    ("bInterfaceProtocol", Number(h("bInterfaceProtocol"))),
                    ("bAlternateSetting", Number(n("bAlternateSetting"))),
                    ("bNumEndpoints", Number(h("bNumEndpoints"))),
                ];
                let name = text_of(&p.join("interface")).unwrap_or_else(|| "IOUSBHostInterface".into());
                self.add(USB_PART, &at, &name, parent, props);
                continue;
            }
            // Where it is plugged in: the bus, and a place on each hub.
            let ports = name.split_once('-').map_or("", |p| p.1);
            let place = ports.split('.').filter_map(|p| p.parse::<i64>().ok()).zip((0..6).rev()).fold(n("busnum") << 24, |l, (p, i)| l | (p & 15) << (4 * i));
            let speed = match text_of(&p.join("speed")).as_deref() {
                Some("1.5") => 0,
                Some("12") => 1,
                Some("480") => 2,
                Some("5000") => 3,
                Some("10000") => 4,
                _ => 5,
            };
            let mut props = vec![
                ("idVendor", Number(h("idVendor"))),
                ("idProduct", Number(h("idProduct"))),
                ("bcdDevice", Number(h("bcdDevice"))),
                ("bDeviceClass", Number(h("bDeviceClass"))),
                ("bDeviceSubClass", Number(h("bDeviceSubClass"))),
                ("bDeviceProtocol", Number(h("bDeviceProtocol"))),
                ("bNumConfigurations", Number(n("bNumConfigurations"))),
                ("bMaxPacketSize0", Number(n("bMaxPacketSize0"))),
                ("locationID", Number(place)),
                ("USB Address", Number(n("devnum"))),
                ("PortNum", Number(ports.rsplit('.').next().and_then(|p| p.parse().ok()).unwrap_or(0))),
                ("Device Speed", Number(speed)),
                // Another each time it is plugged in.
                ("sessionID", Number(n("busnum") << 32 | n("devnum"))),
            ];
            for (file, names) in [
                ("manufacturer", ["USB Vendor Name", "kUSBVendorString"]),
                ("product", ["USB Product Name", "kUSBProductString"]),
                ("serial", ["USB Serial Number", "kUSBSerialNumberString"]),
            ] {
                if let Some(t) = text_of(&p.join(file)) {
                    props.extend(names.map(|k| (k, Text(t.clone()))));
                }
            }
            let name = text_of(&p.join("product")).unwrap_or_else(|| "IOUSBHostDevice".into());
            self.add(USB, &at, &name, parent, props);
        }
    }
    fn networks(&mut self) {
        let mut is_first = true;
        for (name, p) in self.folder("class/net") {
            // Only those of a device: not a tunnel, nor this computer alone.
            let (Some(at), true) = (self.place(&p), p.join("device").exists()) else { continue };
            let address: Vec<u8> = text_of(&p.join("address")).unwrap_or_default().split(':').filter_map(|b| u8::from_str_radix(b, 16).ok()).collect();
            let card = format!("{at}#card");
            let (parent, own) = (self.above(&at), !at.contains("/usb"));
            self.add(NETWORK_CARD, &card, "IOEthernetController", parent, vec![("IOMACAddress", Data(address.clone())), ("IOBuiltin", Yes(own))]);
            let wireless = p.join("wireless").exists() || p.join("phy80211").exists();
            let props = vec![
                ("BSD Name", Text(name.clone())),
                ("IOBuiltin", Yes(own)),
                ("IOPrimaryInterface", Yes(own && std::mem::take(&mut is_first))),
                ("IOMACAddress", Data(address)),
                ("IOMaxTransferUnit", Number(number(&p.join("mtu")).unwrap_or(1500))),
                ("IOInterfaceType", Number(6)),
            ];
            is_first &= !own;
            self.add(if wireless { WIRELESS } else { NETWORK }, &at, &name, Some(card), props);
        }
    }
    fn disk(&mut self, name: &str, p: &Path, whole: Option<(bool, bool)>, above: Option<String>) {
        let Some(at) = self.place(p) else { return };
        const SECTOR: i64 = 512;
        let size = number(&p.join("size")).unwrap_or(0) * SECTOR;
        let (removable, _) = whole.unwrap_or_default();
        let number_of = |i| text_of(&p.join("dev")).and_then(|d| d.split(':').nth(i)?.parse().ok()).unwrap_or(0);
        let props = vec![
            ("BSD Name", Text(name.into())),
            ("BSD Major", Number(number_of(0))),
            ("BSD Minor", Number(number_of(1))),
            ("Size", Number(size)),
            ("Preferred Block Size", Number(number(&p.join("queue/logical_block_size")).unwrap_or(SECTOR))),
            ("Whole", Yes(whole.is_some())),
            ("Leaf", Yes(!std::fs::read_dir(p).into_iter().flatten().flatten().any(|e| e.path().join("partition").exists()))),
            ("Open", Yes(false)),
            ("Removable", Yes(removable)),
            ("Ejectable", Yes(removable)),
            ("Writable", Yes(number(&p.join("ro")) == Some(0))),
        ];
        let shown = text_of(&p.join("device/model")).unwrap_or_else(|| name.into());
        let parent = above.or_else(|| self.above(&at));
        self.add(DISK, &at, &shown, parent, props);
    }
    fn disks(&mut self) {
        for (name, p) in self.folder("class/block") {
            // What is only a file or memory is no disk.
            if p.join("partition").exists() || !p.join("device").exists() {
                continue;
            }
            // A stick in a USB port can be taken out even if it says it is no such disk.
            let Some(at) = self.place(&p) else { continue };
            let removable = number(&p.join("removable")) == Some(1) || at.contains("/usb");
            self.disk(&name, &p, Some((removable, true)), None);
            let mut parts: Vec<_> = std::fs::read_dir(&p).into_iter().flatten().flatten().map(|e| e.path()).filter(|e| e.join("partition").exists()).collect();
            parts.sort();
            for part in parts {
                self.disk(&part.file_name().unwrap_or_default().to_string_lossy(), &part, None, Some(at.clone()));
                if let Some(n) = self.all.last_mut() {
                    n.props.iter_mut().filter(|p| matches!(p.0, "Removable" | "Ejectable")).for_each(|p| p.1 = Yes(removable));
                }
            }
        }
    }
    fn serial(&mut self) {
        for (name, p) in self.folder("class/tty") {
            let known = ["ttyUSB", "ttyACM", "rfcomm"].iter().any(|k| name.starts_with(k));
            let Some(at) = self.place(&p).filter(|_| known) else { continue };
            let node = format!("/dev/{name}");
            let base = name.trim_end_matches(|c: char| c.is_ascii_digit());
            let props = vec![
                ("IOTTYDevice", Text(name.clone())),
                ("IOTTYBaseName", Text(base.into())),
                ("IOTTYSuffix", Text(name[base.len()..].into())),
                ("IOCalloutDevice", Text(node.clone())),
                ("IODialinDevice", Text(node)),
                ("IOSerialBSDClientType", Text("IOSerialStream".into())),
            ];
            let parent = self.above(&at);
            self.add(SERIAL, &at, &name, parent, props);
        }
    }
}
fn read(sys: &Path, p: &power::Power) -> Vec<Node> {
    let mut r = Reading { sys, all: Vec::new() };
    r.computer();
    r.batteries(p);
    r.pci();
    r.usb();
    r.networks();
    r.disks();
    r.serial();
    r.all
}

// ---------------------------------------------------------------- What apps hold

type One = Arc<Node>;
enum Thing {
    Node(One),
    Walk { all: Vec<One>, next: usize, notice: Option<usize> },
    /// Word of one device.
    Interest(usize),
}
struct Notice {
    port: usize,
    callback: usize,
    info: usize,
    /// The walk that new ones come to, or the device it is of.
    about: u32,
    kind: What,
    /// It is told once, and again after the app took all there was.
    armed: bool,
}
enum What {
    Comes(Arc<Wanted>),
    Goes(Arc<Wanted>),
    One(u64),
}
#[derive(Default)]
struct Registry {
    now: Vec<One>,
    things: HashMap<u32, (Thing, u32)>,
    last: u32,
    notices: HashMap<usize, Notice>,
    last_notice: usize,
    watched: bool,
}
fn registry() -> MutexGuard<'static, Registry> {
    static R: OnceLock<Mutex<Registry>> = OnceLock::new();
    R.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}
const SYS: &str = "/sys";
impl Registry {
    /// The devices as they are now; those that are as they were stay the same ones.
    fn renew(&mut self) {
        let new = read(Path::new(SYS), &power::power());
        let old = std::mem::take(&mut self.now);
        self.now = new.into_iter().map(|n| old.iter().find(|o| ***o == n).cloned().unwrap_or_else(|| Arc::new(n))).collect();
    }
    fn devices(&mut self) -> &[One] {
        // While somebody listens for changes, what is here is true.
        if !self.watched || self.now.is_empty() {
            self.renew();
        }
        &self.now
    }
    fn hold(&mut self, t: Thing) -> u32 {
        if let Thing::Node(n) = &t {
            // One device has one name, whatever is known of it now.
            let had = self.things.iter_mut().find(|(_, (t, _))| matches!(t, Thing::Node(o) if o.id == n.id));
            if let Some((name, (old, uses))) = had {
                *uses += 1;
                *old = t;
                return *name;
            }
        }
        const FIRST: u32 = 0x0010_0000;
        self.last = self.last.max(FIRST) + 1;
        self.things.insert(self.last, (t, 1));
        self.last
    }
    fn node(&self, name: u32) -> Option<One> {
        match self.things.get(&name) {
            Some((Thing::Node(n), _)) => Some(n.clone()),
            _ => None,
        }
    }
    fn walk(&mut self, all: Vec<One>) -> u32 {
        self.hold(Thing::Walk { all, next: 0, notice: None })
    }
    fn parent(&self, n: &Node) -> Option<One> {
        let p = n.parent.as_ref()?;
        self.now.iter().find(|x| x.at == *p).cloned()
    }
    fn children(&self, n: &Node) -> Vec<One> {
        self.now.iter().filter(|x| x.parent.as_deref() == Some(&n.at)).cloned().collect()
    }
}

/// What an app looks for, taken out of its table.
#[derive(Debug, Default, PartialEq)]
struct Wanted {
    class: Option<String>,
    names: Vec<String>,
    id: Option<u64>,
    disk: Option<String>,
    /// Each a set that has to be there.
    sets: Vec<Vec<(String, Prop)>>,
    props: Vec<(String, Prop)>,
}
fn prop_of(v: Id) -> Option<Prop> {
    Some(if is_a(v, "NSString") {
        Text(string(v)?)
    } else if is_a(v, "NSData") {
        let (at, n) = (send(v, "bytes", &[]) as *const u8, send(v, "length", &[]) as usize);
        Data(if at.is_null() { Vec::new() } else { unsafe { std::slice::from_raw_parts(at, n) }.to_vec() })
    } else if v == send(class("NSNumber"), "numberWithBool:", &[1]) || v == send(class("NSNumber"), "numberWithBool:", &[0]) {
        Yes(asks(v, "boolValue", &[]))
    } else if is_a(v, "NSNumber") {
        Number(send(v, "longLongValue", &[]) as i64)
    } else {
        return None;
    })
}
fn table_of(d: Id) -> Vec<(String, Id)> {
    list(send(d, "allKeys", &[])).into_iter().filter_map(|k| Some((string(k)?, send(d, "objectForKey:", &[k as usize])))).collect()
}
fn many(v: Id) -> Vec<Id> {
    if is_a(v, "NSArray") { list(v) } else { vec![v] }
}
fn wanted(d: Id) -> Wanted {
    let mut w = Wanted::default();
    for (k, v) in table_of(d) {
        match k.as_str() {
            "IOProviderClass" => w.class = string(v),
            "IONameMatch" => w.names = many(v).into_iter().filter_map(string).collect(),
            "IORegistryEntryID" => w.id = Some(send(v, "longLongValue", &[]) as u64),
            "IOBSDName" | "BSD Name" => w.disk = string(v),
            "IOPropertyMatch" => w.sets = many(v).into_iter().map(|s| table_of(s).into_iter().filter_map(|(k, v)| Some((k, prop_of(v)?))).collect()).collect(),
            "IOServiceFirstMatch" | "IOMatchLaunchServiceData" => {}
            _ => w.props.extend(prop_of(v).map(|p| (k, p))),
        }
    }
    w
}
impl Wanted {
    fn is(&self, n: &Node) -> bool {
        let has = |all: &[(String, Prop)]| {
            all.iter().all(|(k, v)| match (n.get(k), v) {
                (Some(Yes(a)), Number(b)) => *a == (*b != 0),
                (Some(Number(a)), Yes(b)) => (*a != 0) == *b,
                (Some(a), b) => a == b,
                (None, _) => false,
            })
        };
        self.class.as_ref().is_none_or(|c| n.classes.contains(&c.as_str()))
            && (self.names.is_empty() || self.names.iter().any(|x| *x == n.name))
            && self.id.is_none_or(|i| i == n.id)
            && self.disk.as_ref().is_none_or(|d| n.get("BSD Name") == Some(&Text(d.clone())))
            && (self.sets.is_empty() || self.sets.iter().any(|s| has(s)))
            && has(&self.props)
    }
}
/// The functions that look for something let go of the table they are given.
fn taken(d: Id) -> Option<Wanted> {
    (!d.is_null()).then(|| {
        let d = Held::owned(d);
        pooled(|| wanted(d.get()))
    })
}

// ---------------------------------------------------------------- Word of what comes and goes

fn listen() {
    #[repr(C)]
    struct Address {
        family: u16,
        pad: u16,
        pid: u32,
        groups: u32,
    }
    extern "C" {
        fn socket(family: c_int, kind: c_int, protocol: c_int) -> c_int;
        fn bind(fd: c_int, to: *const Address, n: u32) -> c_int;
        fn recv(fd: c_int, at: *mut c_void, n: usize, flags: c_int) -> isize;
    }
    const NETLINK: c_int = 16;
    const RAW: c_int = 3 | 0o2000000;
    const DEVICES: c_int = 15;
    const KERNELS: u32 = 1;
    let fd = unsafe { socket(NETLINK, RAW, DEVICES) };
    let to = Address { family: NETLINK as u16, pad: 0, pid: 0, groups: KERNELS };
    if fd < 0 || unsafe { bind(fd, &to, size_of::<Address>() as u32) } != 0 {
        eprintln!("[obuntu-mac-aot] Devices that come and go cannot be told of: {}", std::io::Error::last_os_error());
        return;
    }
    let mut b = vec![0u8; 8192];
    loop {
        let n = unsafe { recv(fd, b.as_mut_ptr().cast(), b.len(), 0) };
        if n > 0 && b.get(..n as usize).is_some_and(is_only_a_reading) {
            continue;
        }
        if n <= 0 {
            // Too much at once for its place is told so, and then it goes on.
            std::thread::sleep(std::time::Duration::from_millis(50));
            continue;
        }
        // One device is many changes; they are looked at when it is quiet again.
        const QUIET: c_int = 200;
        while unsafe { crate::devices::poll(&mut [fd, 1], 1, QUIET) } > 0 && unsafe { recv(fd, b.as_mut_ptr().cast(), b.len(), 0) } > 0 {}
        changed();
    }
}
/// Whether the kernel tells of a new value (battery, heat, light), not of a device that is looked at here.
fn is_only_a_reading(message: &[u8]) -> bool {
    const OF: [&[u8]; 6] = [b"SUBSYSTEM=power_supply", b"SUBSYSTEM=thermal", b"SUBSYSTEM=backlight", b"SUBSYSTEM=leds", b"SUBSYSTEM=cpu", b"SUBSYSTEM=drm"];
    message.split(|b| *b == 0).any(|w| OF.contains(&w))
}
fn changed() {
    let mut r = registry();
    let old = r.now.clone();
    r.renew();
    let new = r.now.clone();
    drop(r);
    tell(&old, &new);
}
fn tell(old: &[One], new: &[One]) {
    let ids = |l: &[One]| l.iter().map(|n| n.id).collect::<HashSet<_>>();
    let (before, after) = (ids(old), ids(new));
    let came: Vec<One> = new.iter().filter(|n| !before.contains(&n.id)).cloned().collect();
    let went: Vec<One> = old.iter().filter(|n| !after.contains(&n.id)).cloned().collect();
    let other: HashSet<u64> = new.iter().filter(|n| old.iter().any(|o| o.id == n.id && o != *n)).map(|n| n.id).collect();
    const ENDED: u32 = 0xe000_0010;
    const PROPERTIES: u32 = 0xe000_0130;
    let mut news = Vec::new();
    {
        let mut r = registry();
        let r = &mut *r;
        // What is held of a device is what it is now.
        for (t, _) in r.things.values_mut() {
            if let Thing::Node(n) = t {
                if let Some(now) = new.iter().find(|x| x.id == n.id) {
                    *n = now.clone();
                }
            }
        }
        for n in r.notices.values_mut() {
            let (of, wanted) = match &n.kind {
                What::Comes(w) => (&came, w),
                What::Goes(w) => (&went, w),
                What::One(id) => {
                    let what = if went.iter().any(|x| x.id == *id) { Some(ENDED) } else { other.contains(id).then_some(PROPERTIES) };
                    news.extend(what.map(|w| (n.port, n.callback, n.info, n.about, w)));
                    continue;
                }
            };
            let fit: Vec<One> = of.iter().filter(|x| wanted.is(x)).cloned().collect();
            if fit.is_empty() {
                continue;
            }
            if let Some((Thing::Walk { all, .. }, _)) = r.things.get_mut(&n.about) {
                all.extend(fit);
            }
            if std::mem::replace(&mut n.armed, false) {
                news.push((n.port, n.callback, n.info, n.about, 0));
            }
        }
    }
    for (port, callback, info, from, what) in news {
        power::tell(port, callback, info, from, what);
    }
}
fn start_listening() {
    let first = {
        let mut r = registry();
        r.renew();
        !std::mem::replace(&mut r.watched, true)
    };
    if first && obuntu_abi_darwin::gs_tls::spawn_named("devices", listen).is_err() {
        registry().watched = false;
    }
}
extern "C-unwind" fn on_match(port: *mut c_void, kind: *const c_char, matching: Id, callback: usize, info: usize, out: *mut u32) -> i32 {
    let (Some(w), k) = (taken(matching), words_at(kind)) else { return BAD_ARGUMENT };
    if port.is_null() || out.is_null() {
        return BAD_ARGUMENT;
    }
    let w = Arc::new(w);
    let comes = match k.as_str() {
        "IOServicePublish" | "IOServiceMatched" | "IOServiceFirstMatch" | "IOServiceFirstPublish" => true,
        "IOServiceTerminate" | "IOServiceWillTerminate" => false,
        _ => return UNSUPPORTED,
    };
    start_listening();
    let mut r = registry();
    let all = if comes { r.now.iter().filter(|n| w.is(n)).cloned().collect() } else { Vec::new() };
    r.last_notice += 1;
    let id = r.last_notice;
    let walk = r.hold(Thing::Walk { all, next: 0, notice: Some(id) });
    r.notices.insert(id, Notice { port: port as usize, callback, info, about: walk, kind: if comes { What::Comes(w) } else { What::Goes(w) }, armed: false });
    unsafe { *out = walk };
    DONE
}
extern "C" fn on_interest(port: *mut c_void, service: u32, _kind: *const c_char, callback: usize, info: usize, out: *mut u32) -> i32 {
    let Some(n) = registry().node(service) else { return BAD_ARGUMENT };
    if port.is_null() || out.is_null() {
        return BAD_ARGUMENT;
    }
    start_listening();
    let mut r = registry();
    r.last_notice += 1;
    let id = r.last_notice;
    r.notices.insert(id, Notice { port: port as usize, callback, info, about: service, kind: What::One(n.id), armed: true });
    let name = r.hold(Thing::Interest(id));
    unsafe { *out = name };
    DONE
}

// ---------------------------------------------------------------- What apps call

fn words_at(p: *const c_char) -> String {
    if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() }
}
/// The kernel's name of a disk that an app holds.
pub fn disk_name(entry: u32) -> Option<String> {
    match registry().node(entry)?.get("BSD Name")? {
        Text(n) => Some(n.clone()),
        _ => None,
    }
}
/// A disk's entry here, which the caller has to give back; 0 if there is none.
pub fn media(name: &str) -> u32 {
    let mut r = registry();
    let one = r.devices().iter().find(|n| n.classes == DISK && matches!(n.get("BSD Name"), Some(Text(t)) if t == name)).cloned();
    one.map_or(0, |n| r.hold(Thing::Node(n)))
}
/// Puts words where an app has room for them.
fn put(out: *mut c_char, room: usize, s: &str) -> i32 {
    if out.is_null() || s.len() >= room {
        return BAD_ARGUMENT;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(s.as_ptr() as *const c_char, out, s.len());
        *out.add(s.len()) = 0;
    }
    DONE
}
fn table(all: Vec<(&str, Id)>) -> Id {
    let d = send(class("NSMutableDictionary"), "dictionary", &[]);
    for (k, v) in all {
        send(d, "setObject:forKey:", &[v as usize, text(k) as usize]);
    }
    d
}
fn kept(f: impl FnOnce() -> Id) -> Id {
    pooled(|| objc_retain(f()))
}
extern "C" fn matching_class(name: *const c_char) -> Id {
    let n = words_at(name);
    if n.is_empty() { NIL } else { kept(|| table(vec![("IOProviderClass", text(&n))])) }
}
extern "C" fn matching_name(name: *const c_char) -> Id {
    let n = words_at(name);
    if n.is_empty() { NIL } else { kept(|| table(vec![("IONameMatch", text(&n))])) }
}
extern "C" fn matching_disk(_port: u32, _options: u32, name: *const c_char) -> Id {
    let n = words_at(name);
    kept(|| table(vec![("IOProviderClass", text("IOService")), ("BSD Name", text(&n))]))
}
extern "C" fn matching_id(id: u64) -> Id {
    kept(|| table(vec![("IORegistryEntryID", send(class("NSNumber"), "numberWithUnsignedLongLong:", &[id as usize]))]))
}
extern "C" fn first(_port: u32, matching: Id) -> u32 {
    let Some(w) = taken(matching) else { return 0 };
    let mut r = registry();
    let found = r.devices().iter().find(|n| w.is(n)).cloned();
    found.map_or(0, |n| r.hold(Thing::Node(n)))
}
extern "C" fn all_of(_port: u32, matching: Id, out: *mut u32) -> i32 {
    let (Some(w), false) = (taken(matching), out.is_null()) else { return BAD_ARGUMENT };
    let mut r = registry();
    let all = r.devices().iter().filter(|n| w.is(n)).cloned().collect();
    unsafe { *out = r.walk(all) };
    DONE
}
extern "C" fn next(walk: u32) -> u32 {
    let mut r = registry();
    let r = &mut *r;
    let (one, notice) = match r.things.get_mut(&walk) {
        Some((Thing::Walk { all, next, notice }, _)) => {
            let one = all.get(*next).cloned();
            *next += one.is_some() as usize;
            (one, *notice)
        }
        _ => return 0,
    };
    match one {
        Some(n) => r.hold(Thing::Node(n)),
        None => {
            // All is taken, so the app wants to hear of the next.
            if let Some(n) = notice.and_then(|n| r.notices.get_mut(&n)) {
                n.armed = true;
            }
            0
        }
    }
}
extern "C" fn again(walk: u32) {
    if let Some((Thing::Walk { next, .. }, _)) = registry().things.get_mut(&walk) {
        *next = 0;
    }
}
extern "C" fn walk_is_valid(walk: u32) -> bool {
    matches!(registry().things.get(&walk), Some((Thing::Walk { .. }, _)))
}
extern "C" fn retain(o: u32) -> i32 {
    match registry().things.get_mut(&o) {
        Some((_, uses)) => {
            *uses += 1;
            DONE
        }
        None => NOBODY,
    }
}
extern "C" fn release(o: u32) -> i32 {
    let mut r = registry();
    let Some((_, uses)) = r.things.get_mut(&o) else { return NOBODY };
    *uses -= 1;
    if *uses == 0 {
        match r.things.remove(&o) {
            Some((Thing::Walk { notice: Some(n), .. } | Thing::Interest(n), _)) => drop(r.notices.remove(&n)),
            _ => {}
        }
    }
    DONE
}
extern "C" fn uses(o: u32) -> u32 {
    registry().things.get(&o).map_or(0, |t| t.1)
}
extern "C" fn same(a: u32, b: u32) -> bool {
    let r = registry();
    a == b || matches!((r.node(a), r.node(b)), (Some(a), Some(b)) if a.id == b.id)
}
/// Every class that is told of here, with those above it.
fn kinds() -> impl Iterator<Item = &'static [&'static str]> {
    [COMPUTER, POWER, BATTERY, PCI, GPU, USB, USB_PART, NETWORK_CARD, NETWORK, WIRELESS, DISK, SERIAL].into_iter()
}
extern "C-unwind" fn conforms(o: u32, name: *const c_char) -> i32 {
    let n = words_at(name);
    registry().node(o).is_some_and(|x| x.classes.contains(&n.as_str()) || n == "OSObject") as i32
}
extern "C" fn class_name(o: u32, out: *mut c_char) -> i32 {
    const ROOM: usize = 128;
    match registry().node(o) {
        Some(n) => put(out, ROOM, n.classes[0]),
        None => BAD_ARGUMENT,
    }
}
extern "C" fn copy_class(o: u32) -> Id {
    registry().node(o).map_or(NIL, |n| kept(|| text(n.classes[0])))
}
extern "C" fn copy_class_above(c: Id) -> Id {
    let c = string(c).unwrap_or_default();
    let above = kinds().find_map(|k| k.iter().skip_while(|x| **x != c).nth(1));
    above.map_or(NIL, |a| kept(|| text(a)))
}

extern "C" fn root(_port: u32) -> u32 {
    let mut r = registry();
    let first = r.devices().first().cloned();
    first.map_or(0, |n| r.hold(Thing::Node(n)))
}
fn is_plane(p: *const c_char) -> bool {
    matches!(words_at(p).as_str(), "IOService" | "")
}
fn one_near(entry: u32, plane: *const c_char, out: *mut u32, f: impl FnOnce(&Registry, &Node) -> Option<One>) -> i32 {
    if out.is_null() {
        return BAD_ARGUMENT;
    }
    unsafe { *out = 0 };
    let mut r = registry();
    let Some(n) = r.node(entry) else { return BAD_ARGUMENT };
    r.devices();
    match f(&r, &n).filter(|_| is_plane(plane)) {
        Some(n) => {
            unsafe { *out = r.hold(Thing::Node(n)) };
            DONE
        }
        None => NO_DEVICE,
    }
}
extern "C-unwind" fn parent(entry: u32, plane: *const c_char, out: *mut u32) -> i32 {
    one_near(entry, plane, out, |r, n| r.parent(n))
}
extern "C-unwind" fn child(entry: u32, plane: *const c_char, out: *mut u32) -> i32 {
    one_near(entry, plane, out, |r, n| r.children(n).into_iter().next())
}
fn walk_near(entry: u32, plane: *const c_char, out: *mut u32, f: impl FnOnce(&Registry, &Node) -> Vec<One>) -> i32 {
    if out.is_null() {
        return BAD_ARGUMENT;
    }
    let mut r = registry();
    let Some(n) = r.node(entry) else { return BAD_ARGUMENT };
    r.devices();
    let all = if is_plane(plane) { f(&r, &n) } else { Vec::new() };
    unsafe { *out = r.walk(all) };
    DONE
}
extern "C-unwind" fn parents(entry: u32, plane: *const c_char, out: *mut u32) -> i32 {
    walk_near(entry, plane, out, |r, n| r.parent(n).into_iter().collect())
}
extern "C-unwind" fn children(entry: u32, plane: *const c_char, out: *mut u32) -> i32 {
    walk_near(entry, plane, out, |r, n| r.children(n))
}
const DEEP: u32 = 1;
const UPWARDS: u32 = 2;
fn all_near(r: &Registry, n: &Node, how: u32) -> Vec<One> {
    let near = |n: &Node| if how & UPWARDS != 0 { r.parent(n).into_iter().collect() } else { r.children(n) };
    let mut out = Vec::new();
    let mut left = near(n);
    left.reverse();
    while let Some(x) = left.pop() {
        if how & DEEP != 0 {
            left.extend(near(&x).into_iter().rev());
        }
        out.push(x);
    }
    out
}
extern "C-unwind" fn walk_from(entry: u32, plane: *const c_char, how: u32, out: *mut u32) -> i32 {
    walk_near(entry, plane, out, |r, n| all_near(r, n, how))
}
extern "C-unwind" fn walk_all(port: u32, plane: *const c_char, how: u32, out: *mut u32) -> i32 {
    let first = root(port);
    let r = walk_from(first, plane, how, out);
    release(first);
    r
}
fn path_of(r: &Registry, n: &Node) -> String {
    let mut all = vec![n.name.replace('/', ":")];
    let mut at = r.parent(n);
    while let Some(p) = at {
        all.push(p.name.replace('/', ":"));
        at = r.parent(&p);
    }
    all.reverse();
    format!("IOService:/{}", all.join("/"))
}
extern "C-unwind" fn path(entry: u32, plane: *const c_char, out: *mut c_char) -> i32 {
    const ROOM: usize = 512;
    let mut r = registry();
    let Some(n) = r.node(entry).filter(|_| is_plane(plane)) else { return BAD_ARGUMENT };
    r.devices();
    put(out, ROOM, &path_of(&r, &n))
}
extern "C-unwind" fn copy_path(entry: u32, plane: *const c_char) -> Id {
    let mut r = registry();
    let Some(n) = r.node(entry).filter(|_| is_plane(plane)) else { return NIL };
    r.devices();
    let p = path_of(&r, &n);
    drop(r);
    kept(|| text(&p))
}
extern "C-unwind" fn from_path(port: u32, p: *const c_char) -> u32 {
    let p = words_at(p);
    if matches!(p.as_str(), "IOService:/" | "IODeviceTree:/") {
        return root(port);
    }
    let mut r = registry();
    let all = r.devices().to_vec();
    let found = all.into_iter().find(|n| path_of(&r, n) == p);
    found.map_or(0, |n| r.hold(Thing::Node(n)))
}
extern "C" fn copy_from_path(port: u32, p: Id) -> u32 {
    let p = std::ffi::CString::new(string(p).unwrap_or_default()).unwrap_or_default();
    from_path(port, p.as_ptr())
}
extern "C" fn name(entry: u32, out: *mut c_char) -> i32 {
    const ROOM: usize = 128;
    match registry().node(entry) {
        Some(n) => put(out, ROOM, &n.name.chars().take(31).collect::<String>()),
        None => BAD_ARGUMENT,
    }
}
extern "C-unwind" fn name_in(entry: u32, _plane: *const c_char, out: *mut c_char) -> i32 {
    name(entry, out)
}
extern "C" fn id(entry: u32, out: *mut u64) -> i32 {
    match registry().node(entry) {
        Some(n) if !out.is_null() => {
            unsafe { *out = n.id };
            DONE
        }
        _ => BAD_ARGUMENT,
    }
}
extern "C-unwind" fn in_plane(entry: u32, plane: *const c_char) -> bool {
    registry().node(entry).is_some() && is_plane(plane)
}
fn object(p: &Prop) -> Id {
    match p {
        Text(t) => text(t),
        Number(n) => send(class("NSNumber"), "numberWithLongLong:", &[*n as usize]),
        Yes(b) => send(class("NSNumber"), "numberWithBool:", &[*b as usize]),
        Data(d) => send(class("NSData"), "dataWithBytes:length:", &[d.as_ptr() as usize, d.len()]),
    }
}
extern "C" fn properties(entry: u32, out: *mut Id, _alloc: Id, _options: u32) -> i32 {
    let Some(n) = registry().node(entry).filter(|_| !out.is_null()) else { return BAD_ARGUMENT };
    unsafe { *out = kept(|| table(n.props.iter().map(|(k, v)| (*k, object(v))).collect())) };
    DONE
}
extern "C" fn property(entry: u32, key: Id, _alloc: Id, _options: u32) -> Id {
    let (Some(n), Some(k)) = (registry().node(entry), string(key)) else { return NIL };
    n.get(&k).map_or(NIL, |p| kept(|| object(p)))
}
extern "C-unwind" fn search(entry: u32, plane: *const c_char, key: Id, alloc: Id, how: u32) -> Id {
    let own = property(entry, key, alloc, 0);
    let Some(k) = string(key).filter(|_| own.is_null() && how & (DEEP | UPWARDS) != 0 && is_plane(plane)) else { return own };
    let mut r = registry();
    let Some(n) = r.node(entry) else { return NIL };
    r.devices();
    let found = all_near(&r, &n, how).into_iter().find_map(|n| n.get(&k).cloned());
    drop(r);
    found.map_or(NIL, |p| kept(|| object(&p)))
}
extern "C-unwind" fn property_bytes(entry: u32, key: *const c_char, out: *mut u8, size: *mut u32) -> i32 {
    let Some(p) = registry().node(entry).and_then(|n| n.get(&words_at(key)).cloned()) else { return NO_DEVICE };
    let b = match p {
        Text(t) => [t.as_bytes(), &[0]].concat(),
        Number(n) => n.to_le_bytes().to_vec(),
        Yes(b) => vec![b as u8],
        Data(d) => d,
    };
    if out.is_null() || size.is_null() || (unsafe { *size } as usize) < b.len() {
        return BAD_ARGUMENT;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(b.as_ptr(), out, b.len());
        *size = b.len() as u32;
    }
    DONE
}
extern "C" fn set_property(entry: u32, _key: Id, _v: Id) -> i32 {
    // Drivers' settings are the system's.
    if registry().node(entry).is_some() { NOT_ALLOWED } else { BAD_ARGUMENT }
}
extern "C" fn set_properties(entry: u32, _all: Id) -> i32 {
    set_property(entry, NIL, NIL)
}

extern "C" fn open(service: u32, _task: u32, _kind: u32, out: *mut u32) -> i32 {
    if !out.is_null() {
        unsafe { *out = 0 };
    }
    if registry().node(service).is_some() { UNSUPPORTED } else { BAD_ARGUMENT }
}
/// There are no connections, so none is one.
extern "C" fn close(_connection: u32) -> i32 {
    NOBODY
}
#[allow(clippy::too_many_arguments)]
extern "C" fn call_driver(_connection: u32, _which: u32, _a: *const u64, _an: u32, _b: *const c_void, _bn: usize) -> i32 {
    NOBODY
}
extern "C" fn plug_in(service: u32, _kind: Id, _interface: Id, out: *mut usize, score: *mut i32) -> i32 {
    unsafe {
        if !out.is_null() {
            *out = 0;
        }
        if !score.is_null() {
            *score = 0;
        }
    }
    if registry().node(service).is_some() { UNSUPPORTED } else { BAD_ARGUMENT }
}
extern "C" fn busy(service: u32, out: *mut u32) -> i32 {
    if registry().node(service).is_none() || out.is_null() {
        return BAD_ARGUMENT;
    }
    unsafe { *out = 0 };
    DONE
}
/// The kernel is done with a device before it is told of.
extern "C" fn wait_quiet(service: u32, _time: *const u64) -> i32 {
    if registry().node(service).is_some() { DONE } else { BAD_ARGUMENT }
}
extern "C" fn all_quiet(_port: u32, _time: *const u64) -> i32 {
    DONE
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    let functions: &[(&'static str, P)] = &[
        ("_IOServiceMatching", matching_class as P),
        ("_IOServiceNameMatching", matching_name as P),
        ("_IOBSDNameMatching", matching_disk as P),
        ("_IORegistryEntryIDMatching", matching_id as P),
        ("_IOServiceGetMatchingService", first as P),
        ("_IOServiceGetMatchingServices", all_of as P),
        ("_IOServiceAddMatchingNotification", on_match as P),
        ("_IOServiceAddInterestNotification", on_interest as P),
        ("_IOServiceOpen", open as P),
        ("_IOServiceClose", close as P),
        ("_IOServiceGetBusyState", busy as P),
        ("_IOServiceWaitQuiet", wait_quiet as P),
        ("_IOKitWaitQuiet", all_quiet as P),
        ("_IOIteratorNext", next as P),
        ("_IOIteratorReset", again as P),
        ("_IOIteratorIsValid", walk_is_valid as P),
        ("_IOObjectRetain", retain as P),
        ("_IOObjectRelease", release as P),
        ("_IOObjectGetUserRetainCount", uses as P),
        ("_IOObjectGetRetainCount", uses as P),
        ("_IOObjectIsEqualTo", same as P),
        ("_IOObjectConformsTo", conforms as P),
        ("_IOObjectGetClass", class_name as P),
        ("_IOObjectCopyClass", copy_class as P),
        ("_IOObjectCopySuperclassForClass", copy_class_above as P),
        ("_IORegistryGetRootEntry", root as P),
        ("_IORegistryCreateIterator", walk_all as P),
        ("_IORegistryEntryCreateIterator", walk_from as P),
        ("_IORegistryEntryFromPath", from_path as P),
        ("_IORegistryEntryCopyFromPath", copy_from_path as P),
        ("_IORegistryEntryGetPath", path as P),
        ("_IORegistryEntryCopyPath", copy_path as P),
        ("_IORegistryEntryGetName", name as P),
        ("_IORegistryEntryGetNameInPlane", name_in as P),
        ("_IORegistryEntryGetRegistryEntryID", id as P),
        ("_IORegistryEntryInPlane", in_plane as P),
        ("_IORegistryEntryGetParentEntry", parent as P),
        ("_IORegistryEntryGetParentIterator", parents as P),
        ("_IORegistryEntryGetChildEntry", child as P),
        ("_IORegistryEntryGetChildIterator", children as P),
        ("_IORegistryEntryCreateCFProperties", properties as P),
        ("_IORegistryEntryCreateCFProperty", property as P),
        ("_IORegistryEntrySearchCFProperty", search as P),
        ("_IORegistryEntryGetProperty", property_bytes as P),
        ("_IORegistryEntrySetCFProperty", set_property as P),
        ("_IORegistryEntrySetCFProperties", set_properties as P),
        ("_IOCreatePlugInInterfaceForService", plug_in as P),
        ("_IOConnectCallMethod", call_driver as P),
        ("_IOConnectCallScalarMethod", call_driver as P),
        ("_IOConnectCallStructMethod", call_driver as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_all(root: &Path, all: &[(&str, &str)]) {
        for (p, t) in all {
            let p = root.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        }
    }
    fn link(root: &Path, from: &str, to: &str) {
        let p = root.join(from);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(root.join(to), p).unwrap();
    }
    fn a_computer() -> PathBuf {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!("registry-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&d);
        let stick = "devices/pci0/0000:00:14.0/usb1/1-3";
        put_all(&d, &[
            ("devices/pci0/0000:00:14.0/vendor", "0x8086\n"),
            ("devices/pci0/0000:00:14.0/class", "0x0c0330\n"),
            (&format!("{stick}/idVendor"), "0781\n"),
            (&format!("{stick}/idProduct"), "5581\n"),
            (&format!("{stick}/busnum"), "1\n"),
            (&format!("{stick}/product"), "Stick\n"),
            (&format!("{stick}/1-3:1.0/bInterfaceClass"), "08\n"),
            (&format!("{stick}/1-3:1.0/block/sda/size"), "2048\n"),
            (&format!("{stick}/1-3:1.0/block/sda/ro"), "0\n"),
            (&format!("{stick}/1-3:1.0/block/sda/device/model"), "Fast\n"),
            (&format!("{stick}/1-3:1.0/block/sda/sda1/partition"), "1\n"),
            (&format!("{stick}/1-3:1.0/block/sda/sda1/size"), "1024\n"),
        ]);
        link(&d, "bus/pci/devices/0000:00:14.0", "devices/pci0/0000:00:14.0");
        link(&d, "bus/usb/devices/1-3", stick);
        link(&d, "bus/usb/devices/1-3:1.0", &format!("{stick}/1-3:1.0"));
        link(&d, "class/block/sda", &format!("{stick}/1-3:1.0/block/sda"));
        d
    }
    fn nodes(d: &Path) -> Vec<One> {
        read(d, &power::Power::default()).into_iter().map(Arc::new).collect()
    }
    #[test]
    fn devices_are_found_by_what_they_are_and_have() {
        obuntu_abi_foundation::init_foundation_classes();
        let d = a_computer();
        let all = nodes(&d);
        let find = |w: Wanted| all.iter().filter(|n| w.is(n)).cloned().collect::<Vec<_>>();
        let of = |c: &str| Wanted { class: Some(c.into()), ..Default::default() };
        let stick = &find(of("IOUSBDevice"))[0];
        assert_eq!((stick.name.as_str(), stick.get("idVendor"), stick.get("locationID")), ("Stick", Some(&Number(0x781)), Some(&Number(0x0130_0000))));
        let disks = find(of("IOMedia"));
        assert_eq!(disks.iter().map(|x| (x.name.as_str(), x.get("Size"), x.get("Whole"), x.get("Leaf"), x.get("Ejectable"))).collect::<Vec<_>>(), [
            ("Fast", Some(&Number(1 << 20)), Some(&Yes(true)), Some(&Yes(false)), Some(&Yes(true))),
            ("sda1", Some(&Number(1 << 19)), Some(&Yes(false)), Some(&Yes(true)), Some(&Yes(true))),
        ]);
        pooled(|| {
            let yes = send(class("NSNumber"), "numberWithBool:", &[1]);
            let w = wanted(table(vec![("IOProviderClass", text("IOMedia")), ("IOPropertyMatch", table(vec![("Whole", yes)]))]));
            assert_eq!(find(w).len(), 1);
            let w = wanted(table(vec![("IOProviderClass", text("IOUSBDevice")), ("idVendor", send(class("NSNumber"), "numberWithInt:", &[0x782]))]));
            assert!(find(w).is_empty());
        });
        // Up from the part of a disk to the computer.
        let r = Registry { now: all.clone(), ..Default::default() };
        let mut up: Vec<&str> = all_near(&r, &disks[1], DEEP | UPWARDS).iter().map(|n| n.classes[0]).collect();
        assert_eq!(std::mem::take(&mut up), ["IOMedia", "IOUSBHostInterface", "IOUSBHostDevice", "IOPCIDevice", "IOPlatformExpertDevice"]);
        assert!(path_of(&r, stick).ends_with("/Stick"));
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn apps_hold_devices_and_hear_of_new_ones() {
        obuntu_abi_foundation::init_foundation_classes();
        // This computer's own: what is there is not known, but that there is a computer is.
        let one = first(0, matching_class(c"IOPlatformExpertDevice".as_ptr()));
        assert!(one != 0 && root(0) == one);
        assert_eq!((uses(one), release(one), uses(one), conforms(one, c"IOService".as_ptr()), conforms(one, c"IOMedia".as_ptr())), (2, DONE, 1, 1, 0));
        let id = kept(|| text("IOPlatformUUID"));
        assert_eq!(string(objc_autorelease(property(one, id, NIL, 0))).unwrap().len(), 36);
        assert_eq!((first(0, matching_class(c"AppleSMC".as_ptr())), open(one, 0, 0, std::ptr::null_mut()), release(one), release(one)), (0, UNSUPPORTED, DONE, NOBODY));

        // Something is plugged in, of which one app wants to know.
        let d = a_computer();
        let all = nodes(&d);
        let (before, after): (Vec<One>, Vec<One>) = (all.iter().filter(|n| !n.classes.contains(&"IOUSBNub") && n.classes != DISK).cloned().collect(), all);
        let w = Arc::new(Wanted { class: Some("IOUSBDevice".into()), ..Default::default() });
        let (walk, gone) = {
            let mut r = registry();
            let a = r.hold(Thing::Walk { all: vec![], next: 0, notice: Some(900) });
            let b = r.hold(Thing::Walk { all: vec![], next: 0, notice: Some(901) });
            r.notices.insert(900, Notice { port: 0, callback: 0, info: 0, about: a, kind: What::Comes(w.clone()), armed: false });
            r.notices.insert(901, Notice { port: 0, callback: 0, info: 0, about: b, kind: What::Goes(w), armed: false });
            (a, b)
        };
        assert_eq!(next(walk), 0);
        assert!(registry().notices[&900].armed);
        tell(&before, &after);
        assert!(!registry().notices[&900].armed);
        let new = next(walk);
        assert_eq!((new != 0, next(walk), next(gone)), (true, 0, 0));
        tell(&after, &before);
        assert_eq!(next(gone), new);
        assert_eq!((release(walk), release(gone)), (DONE, DONE));
        assert!(!registry().notices.contains_key(&900) && !registry().notices.contains_key(&901));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
