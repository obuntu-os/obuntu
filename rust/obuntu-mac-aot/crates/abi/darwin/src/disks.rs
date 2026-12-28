//! The disks of this computer and what is mounted: read from what the kernel and udev tell, with
//! word of what comes, goes and changes.

use crate::cf_fd::{poll, PollFd};
pub use crate::system_more::Mount;
pub use crate::system_more::kind_of as kind_name;
use crate::system_more::{kind_of, mounts, NETWORK};
use std::collections::HashMap;
use std::ffi::{c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// A disk, or a part of one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Disk {
    /// The kernel's name of it.
    pub name: String,
    pub major: u32,
    pub minor: u32,
    /// The disk that this is a part of.
    pub whole: Option<String>,
    pub has_parts: bool,
    pub bytes: u64,
    pub block: u64,
    pub writable: bool,
    /// It can be taken out while the computer is on.
    pub removable: bool,
    pub internal: bool,
    pub encrypted: bool,
    pub protocol: &'static str,
    pub vendor: String,
    pub model: String,
    pub revision: String,
    /// What the table of parts says that it is, or which table it has.
    pub content: String,
    pub part_name: String,
    pub part_id: String,
    /// The name that a person gave what is on it.
    pub label: String,
    pub id: String,
    /// The file system's own name: `ext4`.
    pub kind: String,
    pub mount: Option<Mount>,
    /// Its place in `/sys`.
    pub at: PathBuf,
}
/// A place that files are at.
#[derive(Clone, Debug, PartialEq)]
pub struct Volume {
    pub name: String,
    pub mount: Mount,
    pub disk: Option<Disk>,
}
impl Volume {
    pub fn is_local(&self) -> bool {
        !NETWORK.contains(&self.mount.kind.as_str())
    }
    /// Whether a person sees it among their disks: not what the system has for itself.
    pub fn is_shown(&self) -> bool {
        self.mount.at == "/" || ["/media/", "/run/media/", "/mnt/"].iter().any(|d| self.mount.at.starts_with(d)) || !self.is_local()
    }
    pub fn is_removable(&self) -> bool {
        self.disk.as_ref().is_some_and(|d| d.removable)
    }
    pub fn id(&self) -> Option<[u8; 16]> {
        id_of(&self.disk.as_ref()?.id)
    }
    pub fn type_name(&self) -> &str {
        type_name(&self.mount.kind)
    }
}
/// What a person calls a file system.
pub fn type_name(kind: &str) -> &str {
    match kind {
        "vfat" => "MS-DOS (FAT)",
        "exfat" => "ExFAT",
        "ntfs3" | "fuseblk" | "ntfs" => "Windows NT File System (NTFS)",
        "iso9660" => "ISO 9660",
        "udf" => "Universal Disk Format (UDF)",
        "hfsplus" => "Mac OS Extended",
        "nfs" | "nfs4" => "NFS",
        "cifs" | "smb3" => "SMB",
        other => other,
    }
}
/// The sixteen bytes of an identifier. One that is shorter, as those of FAT and NTFS are, always
/// gives the same bytes; which ones a Mac would give is not known.
pub fn id_of(s: &str) -> Option<[u8; 16]> {
    if s.is_empty() {
        return None;
    }
    let hex: Vec<u8> = s.bytes().filter(|b| *b != b'-').map(|b| (b as char).to_digit(16).map(|d| d as u8)).collect::<Option<_>>().unwrap_or_default();
    if let Ok(all) = <[u8; 32]>::try_from(hex) {
        return Some(std::array::from_fn(|i| all[2 * i] << 4 | all[2 * i + 1]));
    }
    let hash = |seed: u64| s.bytes().fold(seed, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3)).to_be_bytes();
    let (a, b) = (hash(0xcbf2_9ce4_8422_2325), hash(0x6c62_272e_07bb_0142));
    let mut out: [u8; 16] = std::array::from_fn(|i| if i < 8 { a[i] } else { b[i - 8] });
    // It says of itself that it is made from a name.
    out[6] = out[6] & 0x0f | 0x30;
    out[8] = out[8] & 0x3f | 0x80;
    Some(out)
}
pub fn id_text(b: [u8; 16]) -> String {
    let h: String = b.iter().map(|b| format!("{b:02X}")).collect();
    [&h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]].join("-")
}

fn text(p: &Path) -> String {
    std::fs::read_to_string(p).map(|s| s.trim().to_owned()).unwrap_or_default()
}
/// udev writes what is no letter or number as `\x20`.
fn plain(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::new(), 0);
    while i < b.len() {
        let coded = b[i..].strip_prefix(b"\\x").and_then(|r| u8::from_str_radix(std::str::from_utf8(r.get(..2)?).ok()?, 16).ok());
        out.push(coded.unwrap_or(b[i]));
        i += if coded.is_some() { 4 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}
/// The names that a Mac has for what a table says of a part.
fn content(scheme: &str, kind: &str) -> String {
    let of = |all: &[(&str, &str)], k: &str| all.iter().find(|a| a.0 == k).map(|a| a.1.to_owned());
    if scheme == "dos" {
        let known = [("0x7", "Windows_NTFS"), ("0xb", "DOS_FAT_32"), ("0xc", "Windows_FAT_32"), ("0xe", "Windows_FAT_16"), ("0x83", "Linux"), ("0x82", "Linux_Swap"), ("0x5", "Windows_Extended"), ("0xf", "Windows_Extended")];
        return of(&known, kind).unwrap_or_else(|| kind.trim_start_matches("0x").to_uppercase());
    }
    let known = [("c12a7328-f81f-11d2-ba4b-00a0c93ec93b", "EFI"), ("ebd0a0a2-b9e5-4433-87c0-68b6b72699c7", "Microsoft Basic Data"), ("48465300-0000-11aa-aa11-00306543ecac", "Apple_HFS"), ("7c3457ef-0000-11aa-aa11-00306543ecac", "Apple_APFS")];
    of(&known, kind).unwrap_or_else(|| kind.to_uppercase())
}

/// Where all of this is read.
struct Places<'a> {
    sys: &'a Path,
    udev: &'a Path,
}
impl Places<'_> {
    fn disk(&self, name: &str, mounts: &[Mount]) -> Option<Disk> {
        let at = self.sys.join("class/block").join(name).canonicalize().ok()?;
        let numbers = text(&at.join("dev"));
        let (major, minor) = numbers.split_once(':')?;
        let known = std::fs::read_to_string(self.udev.join(format!("b{numbers}"))).unwrap_or_default();
        let known: HashMap<&str, &str> = known.lines().filter_map(|l| l.strip_prefix("E:")?.split_once('=')).collect();
        let get = |k: &str| known.get(k).copied().unwrap_or_default();
        let is_part = at.join("partition").exists();
        let whole = if is_part { at.parent()? } else { &at };
        let place = whole.to_string_lossy().into_owned();
        let protocol = [("/usb", "USB"), ("/nvme", "PCI-Express"), ("/ata", "SATA"), ("/mmc", "Secure Digital"), ("/virtual/", "Virtual Interface"), ("/virtio", "Virtual Interface")];
        let protocol = protocol.iter().find(|p| place.contains(p.0)).map_or("SCSI", |p| p.1);
        // A stick in a USB port can be taken out even if it says it is no such disk.
        let removable = protocol == "USB" || text(&whole.join("removable")) == "1";
        let device = |f: &str| text(&whole.join("device").join(f));
        let scheme = get("ID_PART_ENTRY_SCHEME");
        const SECTOR: u64 = 512;
        Some(Disk {
            name: name.into(),
            major: major.parse().ok()?,
            minor: minor.parse().ok()?,
            whole: is_part.then(|| whole.file_name().map(|n| n.to_string_lossy().into_owned())).flatten(),
            has_parts: std::fs::read_dir(&at).into_iter().flatten().flatten().any(|e| e.path().join("partition").exists()),
            bytes: text(&at.join("size")).parse::<u64>().unwrap_or(0) * SECTOR,
            block: text(&whole.join("queue/logical_block_size")).parse().unwrap_or(SECTOR),
            writable: text(&at.join("ro")) == "0",
            removable,
            internal: !removable && protocol != "Virtual Interface",
            encrypted: get("ID_FS_USAGE") == "crypto" || text(&at.join("dm/uuid")).starts_with("CRYPT-"),
            protocol,
            vendor: device("vendor"),
            model: Some(device("model")).filter(|m| !m.is_empty()).unwrap_or_else(|| text(&at.join("dm/name"))),
            revision: Some(device("firmware_rev")).filter(|m| !m.is_empty()).unwrap_or_else(|| device("rev")),
            content: match (is_part, get("ID_PART_TABLE_TYPE")) {
                (true, _) => content(scheme, get("ID_PART_ENTRY_TYPE")),
                (_, "gpt") => "GUID_partition_scheme".into(),
                (_, "dos") => "FDisk_partition_scheme".into(),
                _ => String::new(),
            },
            part_name: plain(get("ID_PART_ENTRY_NAME")),
            part_id: get("ID_PART_ENTRY_UUID").into(),
            label: plain(get("ID_FS_LABEL_ENC")),
            id: get("ID_FS_UUID").into(),
            kind: if get("ID_FS_USAGE") == "filesystem" { get("ID_FS_TYPE").into() } else { String::new() },
            // Some file systems have numbers of their own, and only tell where they came from.
            mount: mounts.iter().find(|m| m.device == numbers || !m.from.is_empty() && m.device.starts_with("0:") && is_of(&m.from, name)).cloned(),
            at,
        })
    }
    fn disks(&self, mounts: &[Mount]) -> Vec<Disk> {
        let mut names: Vec<_> = std::fs::read_dir(self.sys.join("class/block")).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        let all = names.iter().filter_map(|n| self.disk(n, mounts));
        // Not memory, places for a disk that has none in it, nor packages that look like disks.
        all.filter(|d| d.bytes > 0 && !d.name.starts_with("zram") && !d.name.starts_with("ram") && d.kind != "squashfs" && d.mount.as_ref().is_none_or(|m| m.kind != "squashfs")).collect()
    }
}
fn is_of(from: &str, name: &str) -> bool {
    from.starts_with("/dev/") && std::fs::canonicalize(from).is_ok_and(|p| p.file_name().is_some_and(|n| n == name))
}
const HERE: (&str, &str) = ("/sys", "/run/udev/data");
fn here() -> Places<'static> {
    Places { sys: Path::new(HERE.0), udev: Path::new(HERE.1) }
}
/// Every disk and part there is now.
pub fn disks() -> Vec<Disk> {
    here().disks(&mounts())
}
pub fn disk(name: &str) -> Option<Disk> {
    here().disk(name.trim_start_matches("/dev/"), &mounts())
}
fn volume(m: &Mount, disks: &[Disk]) -> Volume {
    let disk = disks.iter().find(|d| d.mount.as_ref().is_some_and(|x| x.device == m.device)).cloned();
    let last = || if m.at == "/" { "Obuntu".into() } else { m.at.rsplit('/').next().unwrap_or_default().to_owned() };
    let name = disk.as_ref().map(|d| d.label.clone()).filter(|l| !l.is_empty()).unwrap_or_else(last);
    Volume { name, mount: m.clone(), disk }
}
/// Every place that a person has files at.
pub fn volumes() -> Vec<Volume> {
    let all = mounts();
    let disks = here().disks(&all);
    volumes_among(&all, &disks)
}
fn volumes_among(all: &[Mount], disks: &[Disk]) -> Vec<Volume> {
    let mut out: Vec<Volume> = Vec::new();
    for m in all {
        let counts = m.at == "/" || m.from.starts_with("/dev/") || NETWORK.contains(&m.kind.as_str());
        // A disk that is at a second place too is still one.
        if counts && m.kind != "squashfs" && !out.iter().any(|v| v.mount.device == m.device && m.at != "/") {
            // What is mounted over another hides it.
            out.retain(|v| v.mount.at != m.at);
            out.push(volume(m, disks));
        }
    }
    out
}
/// The volume that a file is on.
pub fn volume_of(path: &Path) -> Option<Volume> {
    let real = path.canonicalize().ok()?;
    let all = mounts();
    let m = all.iter().enumerate().filter(|(_, m)| real.starts_with(&m.at)).max_by_key(|(i, m)| (m.at.len(), *i))?.1;
    let name = std::fs::canonicalize(format!("{}/dev/block/{}", HERE.0, m.device)).ok().or_else(|| std::fs::canonicalize(&m.from).ok().filter(|_| m.from.starts_with("/dev/")));
    let disk = name.and_then(|p| here().disk(&p.file_name()?.to_string_lossy(), &all));
    Some(volume(m, disk.as_slice()))
}
/// The bytes of a file system: all, those that are free, and those that this person may use.
pub fn space(at: &Path) -> Option<[u64; 3]> {
    let s = file_system(at)?;
    Some([s.f_blocks, s.f_bfree, s.f_bavail].map(|n| n * s.f_bsize as u64))
}
pub fn file_system(at: &Path) -> Option<crate::posix::DarwinStatFs> {
    use std::os::unix::ffi::OsStrExt;
    let at = std::ffi::CString::new(at.as_os_str().as_bytes()).ok()?;
    let mut s = std::mem::MaybeUninit::zeroed();
    // SAFETY: zeroes are one, and it was filled in.
    (crate::posix::darwin_statfs(at.as_ptr(), s.as_mut_ptr()) == 0).then(|| unsafe { s.assume_init() })
}
/// What a Mac calls the file system that is on a disk.
pub fn kind_on(d: &Disk) -> &str {
    kind_of(d.mount.as_ref().map_or(&d.kind, |m| &m.kind))
}

// ---------------------------------------------------------------- Word of what changes

type Told = Box<dyn Fn() + Send + Sync>;
static TOLD: Mutex<Vec<&'static Told>> = Mutex::new(Vec::new());
/// Has `f` called from a thread of its own each time that a disk came, went or was mounted.
pub fn on_change(f: impl Fn() + Send + Sync + 'static) {
    let mut all = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    // They are few, and are for as long as the app runs.
    let f: Told = Box::new(f);
    all.push(Box::leak(Box::new(f)));
    if all.len() == 1 {
        if let Err(e) = crate::gs_tls::spawn_named("disks", watch) {
            eprintln!("[obuntu-mac-aot] Disks that come and go cannot be told of: {e}");
        }
    }
}
extern "C" {
    fn socket(family: c_int, kind: c_int, protocol: c_int) -> c_int;
    fn bind(fd: c_int, to: *const u8, n: u32) -> c_int;
    fn recv(fd: c_int, at: *mut c_void, n: usize, flags: c_int) -> isize;
}
/// What udev tells once it knows a device; -1 if it cannot be heard.
fn udev() -> c_int {
    const NETLINK: c_int = 16;
    const RAW_CLOSED_ON_EXEC: c_int = 3 | 0o2000000;
    const DEVICES: c_int = 15;
    const UDEVS: u32 = 2;
    let fd = unsafe { socket(NETLINK, RAW_CLOSED_ON_EXEC, DEVICES) };
    if fd >= 0 {
        unsafe { bind(fd, [NETLINK as u32, 0, UDEVS].as_ptr().cast(), 12) };
    }
    fd
}
fn watch() {
    use std::os::fd::AsRawFd;
    const READ: i16 = 1;
    const CHANGED: i16 = 2 | 8;
    let list = std::fs::File::open("/proc/self/mountinfo");
    let mut on = [PollFd { fd: list.as_ref().map_or(-1, |f| f.as_raw_fd()), events: 2, revents: 0 }, PollFd { fd: udev(), events: READ, revents: 0 }];
    let mut b = vec![0u8; 16384];
    let mut news = false;
    loop {
        // One disk is many changes; they are looked at when it is quiet again.
        const QUIET: c_int = 150;
        const FOREVER: c_int = -1;
        let n = unsafe { poll(on.as_mut_ptr(), 2, if news { QUIET } else { FOREVER }) };
        if n == 0 {
            news = false;
            let all: Vec<&'static Told> = TOLD.lock().unwrap_or_else(|e| e.into_inner()).clone();
            all.iter().for_each(|f| f());
            continue;
        }
        if n < 0 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            continue;
        }
        news |= on[0].revents & CHANGED != 0;
        if on[1].revents != 0 {
            const DO_NOT_WAIT: c_int = 0x40;
            let n = unsafe { recv(on[1].fd, b.as_mut_ptr().cast(), b.len(), DO_NOT_WAIT) };
            // Too much at once for its place is told as an error: then something came.
            news |= n < 0 || b[..n as usize].split(|b| *b == 0).any(|w| w == b"SUBSYSTEM=block");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stick_and_its_parts_are_read() {
        let d = std::env::temp_dir().join(format!("disks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let write = |p: &str, t: &str| {
            let p = d.join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        };
        let stick = "sys/devices/pci/usb1/1-2/block/sdb";
        for (f, t) in [("dev", "8:16"), ("size", "2048"), ("ro", "0"), ("removable", "0"), ("queue/logical_block_size", "4096"), ("device/vendor", "Good  "), ("device/model", "Stick "), ("sdb1/dev", "8:17"), ("sdb1/size", "1024"), ("sdb1/ro", "1"), ("sdb1/partition", "1")] {
            write(&format!("{stick}/{f}"), t);
        }
        std::fs::create_dir_all(d.join("sys/class/block")).unwrap();
        for (n, to) in [("sdb", stick.to_owned()), ("sdb1", format!("{stick}/sdb1"))] {
            std::os::unix::fs::symlink(d.join(to), d.join("sys/class/block").join(n)).unwrap();
        }
        write("udev/b8:16", "E:ID_PART_TABLE_TYPE=gpt\n");
        write("udev/b8:17", "S:x\nE:ID_FS_USAGE=filesystem\nE:ID_FS_TYPE=vfat\nE:ID_FS_LABEL_ENC=My\\x20Stick\nE:ID_FS_UUID=9348-4BD3\nE:ID_PART_ENTRY_SCHEME=gpt\nE:ID_PART_ENTRY_TYPE=ebd0a0a2-b9e5-4433-87c0-68b6b72699c7\n");
        let list = "1 0 252:1 / / rw - ext4 /dev/root rw\n2 1 8:17 / /media/me/My\\040Stick ro - vfat /dev/sdb1 rw\n3 1 8:17 /a /elsewhere ro - vfat /dev/sdb1 rw\n4 1 0:9 / /proc rw - proc proc rw\n5 1 7:1 / /snap/x ro - squashfs /dev/loop1 ro\n6 1 0:50 / /mnt/share rw - cifs //far/away rw\n";
        let mounts = crate::system_more::mounts_in(list);
        let all = Places { sys: &d.join("sys"), udev: &d.join("udev") }.disks(&mounts);
        assert_eq!(all.len(), 2);
        let (w, p) = (&all[0], &all[1]);
        assert_eq!((w.whole.as_deref(), w.has_parts, w.bytes, w.content.as_str(), w.protocol), (None, true, 1 << 20, "GUID_partition_scheme", "USB"));
        assert_eq!((w.vendor.as_str(), w.model.as_str(), w.removable, w.internal, w.writable), ("Good", "Stick", true, false, true));
        assert_eq!((p.whole.as_deref(), p.block, p.label.as_str(), p.content.as_str(), kind_on(p)), (Some("sdb"), 4096, "My Stick", "Microsoft Basic Data", "msdos"));
        assert!(!p.writable && p.removable && p.mount.as_ref().unwrap().at == "/media/me/My Stick");
        let v = volumes_among(&mounts, &all);
        let seen: Vec<_> = v.iter().map(|v| (v.name.as_str(), v.mount.at.as_str(), v.is_local(), v.is_shown(), v.is_removable())).collect();
        assert_eq!(seen, [("Obuntu", "/", true, true, false), ("My Stick", "/media/me/My Stick", true, true, true), ("share", "/mnt/share", false, true, false)]);
        assert_eq!(id_text(v[1].id().unwrap()).as_bytes()[14], b'3');
        assert_eq!(id_of("8f93f40d-3821-4ddf-ae7b-ee37db81ddd7").map(id_text).as_deref(), Some("8F93F40D-3821-4DDF-AE7B-EE37DB81DDD7"));
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn this_computer_has_a_volume_for_everything() {
        let v = volume_of(Path::new("/")).unwrap();
        assert_eq!(v.mount.at, "/");
        assert!(volumes().iter().any(|v| v.mount.at == "/"));
        let [all, free, mine] = space(Path::new("/")).unwrap();
        assert!(all >= free && free >= mine && all > 0);
        assert!(volume_of(Path::new("/no/such/place")).is_none());
    }
}
