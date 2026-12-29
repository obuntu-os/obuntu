//! The devices there are, by hidraw, and how to talk to one.

use crate::descriptor::{Descriptor, Kind};
use std::ffi::{c_char, c_int, c_ulong, c_void, CString};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

extern "C" {
    fn open(path: *const c_char, flags: c_int, ...) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn read(fd: c_int, at: *mut c_void, n: usize) -> isize;
    fn write(fd: c_int, at: *const c_void, n: usize) -> isize;
    fn ioctl(fd: c_int, what: c_ulong, ...) -> c_int;
    pub(crate) fn poll(fds: *mut [i32; 2], n: c_ulong, ms: c_int) -> c_int;
    fn inotify_init1(flags: c_int) -> c_int;
    fn inotify_add_watch(fd: c_int, path: *const c_char, mask: u32) -> c_int;
}
const READ_WRITE: c_int = 2;
const CLOSED_BY_EXEC: c_int = 0o2000000;
const NON_BLOCKING: c_int = 0o4000;

/// A device as the system tells of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    pub node: PathBuf,
    pub vendor: u32,
    pub product: u32,
    pub version: u32,
    pub name: String,
    pub maker: String,
    pub serial: String,
    pub transport: &'static str,
    pub location: u32,
    pub descriptor: Vec<u8>,
}
fn text(p: PathBuf) -> String {
    std::fs::read_to_string(p).unwrap_or_default().trim().to_owned()
}
fn hex(s: &str) -> u32 {
    u32::from_str_radix(s, 16).unwrap_or(0)
}
/// Those in a folder like `/sys/class/hidraw`.
pub fn all(class: &Path) -> Vec<About> {
    let mut found: Vec<About> = std::fs::read_dir(class).into_iter().flatten().flatten().filter_map(|e| about(&e.path())).collect();
    found.sort_by(|a, b| a.node.cmp(&b.node));
    found
}
fn about(of: &Path) -> Option<About> {
    let device = std::fs::canonicalize(of.join("device")).ok()?;
    let said = text(device.join("uevent"));
    let get = |k: &str| said.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).unwrap_or_default().to_owned();
    let id = get("HID_ID");
    let mut parts = id.split(':').map(hex);
    let (bus, vendor, product) = (parts.next()?, parts.next()?, parts.next()?);
    const USB: u32 = 3;
    const BLUETOOTH: u32 = 5;
    // A USB device has more to say, further up.
    let usb = if bus == USB { device.ancestors().find(|a| a.join("busnum").exists()) } else { None };
    let (maker, name) = usb.map_or((String::new(), String::new()), |u| (text(u.join("manufacturer")), text(u.join("product"))));
    // As macOS numbers places: the bus, then the port on each hub.
    let location = usb.map_or(0, |u| {
        let ports = text(u.join("devpath")).split('.').filter_map(|p| p.parse::<u32>().ok()).take(6).enumerate().fold(0, |n, (i, p)| n | (p & 15) << (20 - 4 * i));
        text(u.join("busnum")).parse::<u32>().unwrap_or(0) << 24 | ports
    });
    Some(About {
        node: Path::new("/dev").join(of.file_name()?),
        vendor,
        product,
        version: usb.map_or(0, |u| hex(&text(u.join("bcdDevice")))),
        name: if name.is_empty() { get("HID_NAME") } else { name },
        maker,
        serial: get("HID_UNIQ"),
        transport: match bus {
            USB => "USB",
            BLUETOOTH => "Bluetooth",
            0x18 => "I2C",
            0x1c => "SPI",
            _ => "Virtual",
        },
        location,
        descriptor: std::fs::read(device.join("report_descriptor")).ok()?,
    })
}

/// A device that is open.
pub struct Port {
    fd: c_int,
    numbered: bool,
    /// One writes at a time.
    turn: Mutex<()>,
}
impl Drop for Port {
    fn drop(&mut self) {
        unsafe { close(self.fd) };
    }
}
/// `_IOC(read and write, 'H', n, size)`.
fn request(n: c_ulong, size: usize) -> c_ulong {
    3 << 30 | (size as c_ulong) << 16 | (b'H' as c_ulong) << 8 | n
}
impl Port {
    pub fn open(node: &Path, d: &Descriptor) -> std::io::Result<Port> {
        let path = CString::new(node.to_string_lossy().as_bytes())?;
        let fd = unsafe { open(path.as_ptr(), READ_WRITE | CLOSED_BY_EXEC | NON_BLOCKING) };
        if fd < 0 { Err(std::io::Error::last_os_error()) } else { Ok(Port::of(fd, d)) }
    }
    pub fn of(fd: c_int, d: &Descriptor) -> Port {
        Port { fd, numbered: d.numbered, turn: Mutex::new(()) }
    }
    /// The next report with its number; `Ok(None)` if none came in this time, an error when
    /// the device is gone.
    pub fn next(&self, longest: usize, ms: c_int) -> std::io::Result<Option<(u8, Vec<u8>)>> {
        const IN: i32 = 1;
        let mut wait = [self.fd, IN];
        if unsafe { poll(&mut wait, 1, ms) } <= 0 {
            return Ok(None);
        }
        let mut b = vec![0u8; longest.max(64)];
        let n = unsafe { read(self.fd, b.as_mut_ptr() as *mut c_void, b.len()) };
        if n < 0 {
            let e = std::io::Error::last_os_error();
            return if e.kind() == std::io::ErrorKind::WouldBlock { Ok(None) } else { Err(e) };
        }
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        b.truncate(n as usize);
        Ok(Some((if self.numbered { b[0] } else { 0 }, b)))
    }
    /// What goes to the device: the report's number first, 0 for the only one.
    fn whole(&self, report: u8, data: &[u8]) -> Vec<u8> {
        if report != 0 && data.first() == Some(&report) { data.to_vec() } else { [&[report], data].concat() }
    }
    pub fn send(&self, kind: Kind, report: u8, data: &[u8]) -> std::io::Result<()> {
        let mut b = self.whole(report, data);
        let _turn = self.turn.lock().unwrap_or_else(|e| e.into_inner());
        const SET_FEATURE: c_ulong = 6;
        let r = match kind {
            Kind::Feature => unsafe { ioctl(self.fd, request(SET_FEATURE, b.len()), b.as_mut_ptr()) as isize },
            _ => unsafe { write(self.fd, b.as_ptr() as *const c_void, b.len()) },
        };
        if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
    }
    /// Asks for a report; it comes as macOS gives it, with its number only if it has one.
    pub fn ask(&self, kind: Kind, report: u8, most: usize) -> std::io::Result<Vec<u8>> {
        const GET_FEATURE: c_ulong = 7;
        const GET_INPUT: c_ulong = 10;
        const GET_OUTPUT: c_ulong = 12;
        let what = [GET_INPUT, GET_OUTPUT, GET_FEATURE][kind as usize];
        let mut b = vec![0u8; most + 1];
        b[0] = report;
        let n = unsafe { ioctl(self.fd, request(what, b.len()), b.as_mut_ptr()) };
        if n < 0 {
            return Err(std::io::Error::last_os_error());
        }
        b.truncate(n as usize);
        Ok(if report == 0 && !b.is_empty() { b.split_off(1) } else { b })
    }
}

/// Calls `f` whenever something in a folder of devices comes, goes or may be opened.
pub fn watch(folder: &Path, starting: &'static str, f: impl Fn() + Send + 'static) {
    const CREATED: u32 = 0x100;
    const DELETED: u32 = 0x200;
    const ATTRIBUTES: u32 = 4;
    let Ok(path) = CString::new(folder.to_string_lossy().as_bytes()) else { return };
    let fd = unsafe { inotify_init1(CLOSED_BY_EXEC) };
    if fd < 0 || unsafe { inotify_add_watch(fd, path.as_ptr(), CREATED | DELETED | ATTRIBUTES) } < 0 {
        return;
    }
    let _ = obuntu_abi_darwin::gs_tls::spawn_named("device watch", move || loop {
        let mut b = [0u8; 4096];
        let n = unsafe { read(fd, b.as_mut_ptr() as *mut c_void, b.len()) };
        if n <= 0 {
            return;
        }
        // Each is 16 bytes, the last four of which say how long the name after them is.
        let (mut at, mut mine) = (0, false);
        while at + 16 <= n as usize {
            let long = u32::from_ne_bytes(b[at + 12..at + 16].try_into().unwrap_or_default()) as usize;
            mine |= b.get(at + 16..at + 16 + long).is_some_and(|n| n.starts_with(starting.as_bytes()));
            at += 16 + long;
        }
        if mine {
            f();
        }
    });
}
