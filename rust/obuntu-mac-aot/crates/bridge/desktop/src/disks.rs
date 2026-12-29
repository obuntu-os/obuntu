//! `DiskArbitration`, and what `NSWorkspace` and `NSFileManager` do with disks: which there are,
//! word of those that come and go, and mounting, unmounting and ejecting them. The last is done
//! by the system's own service for disks (`udisks2`), which asks the person where it has to.
//!
//! An app is asked for its approval only of what is done through this app: other programs of
//! this computer ask nobody. A claim is likewise only among the parts of one app.

use crate::bus::{Bus, Value};
use obuntu_abi_darwin::disks::{self, Disk, Mount};
use obuntu_abi_darwin::guest_call::call_c;
use obuntu_abi_darwin::{cf_extra, power, queues, runloop, sync, work_blocks};
use obuntu_abi_foundation::support::*;
use obuntu_abi_foundation::{notifications, toll_free, volumes};
use obuntu_abi_objc::blocks::{block_release, host_block};
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::Path;
use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

const SESSION: &str = "OBDASession";
const DISK: &str = "OBDADisk";
const DISSENTER: &str = "OBDADissenter";
const TYPES: [(&str, usize); 3] = [(SESSION, 370), (DISK, 371), (DISSENTER, 372)];

const FAILED: u32 = 0xf8da_0001;
const BUSY: u32 = 0xf8da_0002;
const BAD_ARGUMENT: u32 = 0xf8da_0003;
const EXCLUSIVE: u32 = 0xf8da_0004;
const NOT_FOUND: u32 = 0xf8da_0006;
const NOT_MOUNTED: u32 = 0xf8da_0007;
const NOT_PRIVILEGED: u32 = 0xf8da_0009;
const NOT_READY: u32 = 0xf8da_000a;
const UNSUPPORTED: u32 = 0xf8da_000c;
/// Why something was not done.
type No = (u32, String);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- What is known of a disk

#[derive(Clone, Debug, PartialEq)]
enum Fact {
    Text(String),
    Number(u64),
    Is(bool),
    Folder(String),
    Mark([u8; 16]),
}
use Fact::*;
impl Fact {
    /// What an app gets of it, which the caller owns nothing of.
    fn object(&self) -> Id {
        match self {
            Text(s) => text(s),
            Number(n) => send(class("NSNumber"), "numberWithUnsignedLongLong:", &[*n as usize]),
            Is(b) => send(class("NSNumber"), "numberWithBool:", &[*b as usize]),
            Folder(p) => volumes::folder_url(Path::new(p)),
            Mark(bytes) => objc_autorelease(cf_extra::cf_uuid_create_from_bytes(std::ptr::null(), cf_extra::CfUuidBytes { bytes: *bytes })),
        }
    }
    fn is(&self, wanted: Id) -> bool {
        match self {
            _ if wanted.is_null() => false,
            Mark(b) => cf_extra::cf_get_type_id(wanted) == cf_extra::CF_TYPE_ID_UUID && cf_extra::cf_uuid_get_uuid_bytes(wanted).bytes == *b,
            Folder(p) => string(send(wanted, "path", &[])).is_some_and(|w| Path::new(&w) == Path::new(p)),
            _ => asks(self.object(), "isEqual:", &[wanted as usize]),
        }
    }
}
/// A disk, or a place of another computer that is mounted, as it was at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
struct Known {
    /// The kernel's name of it, or for a place its path.
    key: String,
    facts: Vec<(&'static str, Fact)>,
}
impl Known {
    fn of_disk(d: &Disk) -> Known {
        let mut f = vec![
            ("DAMediaBSDName", Text(d.name.clone())),
            ("DAMediaBSDMajor", Number(d.major.into())),
            ("DAMediaBSDMinor", Number(d.minor.into())),
            ("DAMediaBSDUnit", Number(unit(d.whole.as_ref().unwrap_or(&d.name)))),
            ("DAMediaBlockSize", Number(d.block)),
            ("DAMediaSize", Number(d.bytes)),
            ("DAMediaWhole", Is(d.whole.is_none())),
            ("DAMediaLeaf", Is(!d.has_parts)),
            ("DAMediaWritable", Is(d.writable)),
            ("DAMediaRemovable", Is(d.removable)),
            ("DAMediaEjectable", Is(d.removable)),
            ("DAMediaEncrypted", Is(d.encrypted)),
            ("DAMediaKind", Text("IOMedia".into())),
            ("DAMediaPath", Text(format!("IODeviceTree:{}", d.at.strip_prefix("/sys").unwrap_or(&d.at).display()))),
            ("DADeviceInternal", Is(d.internal)),
            ("DADeviceProtocol", Text(d.protocol.into())),
            ("DAVolumeMountable", Is(!d.kind.is_empty())),
            ("DAVolumeNetwork", Is(false)),
        ];
        let model = [d.vendor.as_str(), d.model.as_str()].join(" ");
        let name = if d.whole.is_some() { d.part_name.clone() } else { format!("{} Media", model.trim()) };
        for (k, t) in [("DAMediaName", &name), ("DAMediaContent", &d.content), ("DADeviceModel", &d.model), ("DADeviceVendor", &d.vendor), ("DADeviceRevision", &d.revision)] {
            if !t.is_empty() || k == "DAMediaName" {
                f.push((k, Text(t.clone())));
            }
        }
        f.extend(disks::id_of(&d.part_id).map(|i| ("DAMediaUUID", Mark(i))));
        if !d.kind.is_empty() {
            f.push(("DAVolumeKind", Text(disks::kind_on(d).into())));
            f.push(("DAVolumeType", Text(disks::type_name(&d.kind).into())));
            f.extend(disks::id_of(&d.id).map(|i| ("DAVolumeUUID", Mark(i))));
        }
        let at = d.mount.as_ref().map(|m| m.at.as_str());
        let last = || Some(if at? == "/" { "Obuntu" } else { at?.rsplit('/').next()? }.to_owned());
        f.extend(Some(d.label.clone()).filter(|l| !l.is_empty()).or_else(last).map(|n| ("DAVolumeName", Text(n))));
        f.extend(at.map(|a| ("DAVolumePath", Folder(a.into()))));
        Known { key: d.name.clone(), facts: f }
    }
    fn of_place(m: &Mount, name: &str) -> Known {
        let facts = vec![("DAVolumeNetwork", Is(true)), ("DAVolumeMountable", Is(true)), ("DAVolumeKind", Text(disks::kind_name(&m.kind).into())), ("DAVolumeType", Text(disks::type_name(&m.kind).into())), ("DAVolumeName", Text(name.into())), ("DAVolumePath", Folder(m.at.clone()))];
        Known { key: m.at.clone(), facts }
    }
    fn get(&self, k: &str) -> Option<&Fact> {
        self.facts.iter().find(|f| f.0 == k).map(|f| &f.1)
    }
    fn at(&self) -> Option<&str> {
        match self.get("DAVolumePath") {
            Some(Folder(p)) => Some(p),
            _ => None,
        }
    }
    fn is_whole(&self) -> bool {
        self.get("DAMediaWhole") == Some(&Is(true))
    }
    fn description(&self) -> Id {
        let d = send(class("NSMutableDictionary"), "dictionary", &[]);
        for (k, f) in &self.facts {
            send(d, "setObject:forKey:", &[f.object() as usize, text(k) as usize]);
        }
        d
    }
    /// Whether it is one of those an app wants: all of its table has to be so. No table is any.
    fn fits(&self, wanted: Id) -> bool {
        wanted.is_null() || list(send(wanted, "allKeys", &[])).into_iter().all(|k| {
            let v = send(wanted, "objectForKey:", &[k as usize]);
            string(k).is_some_and(|k| self.get(&k).is_some_and(|f| f.is(v)))
        })
    }
    fn differs(&self, old: &Known) -> Vec<&'static str> {
        let mut all: Vec<&'static str> = self.facts.iter().chain(&old.facts).map(|f| f.0).filter(|k| self.get(k) != old.get(k)).collect();
        all.sort();
        all.dedup();
        all
    }
}
/// `sdb` is the second, and `nvme1n1` too.
fn unit(name: &str) -> u64 {
    let digits: String = name.chars().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect();
    let letters = || name.strip_prefix("sd").or_else(|| name.strip_prefix("vd")).unwrap_or("a").bytes().fold(0u64, |n, b| n * 26 + (b.saturating_sub(b'a') as u64) + 1) - 1;
    digits.parse().unwrap_or_else(|_| letters())
}
/// All there are now.
fn all() -> Vec<Known> {
    let places = disks::volumes().into_iter().filter(|v| !v.is_local()).map(|v| Known::of_place(&v.mount, &v.name));
    disks::disks().iter().map(Known::of_disk).chain(places).collect()
}
fn now(key: &str) -> Option<Known> {
    if key.starts_with('/') { all().into_iter().find(|k| k.key == key) } else { disks::disk(key).map(|d| Known::of_disk(&d)) }
}

// ---------------------------------------------------------------- What an app holds

#[derive(Default)]
struct DiskObject {
    known: Known,
    name: CString,
    options: u32,
    /// The one it was made with.
    session: Weak,
}
fn disk_object(k: Known) -> Id {
    let name = if k.key.starts_with('/') { CString::default() } else { CString::new(k.key.as_str()).unwrap_or_default() };
    make(class(DISK), DiskObject { known: k, name, ..Default::default() })
}
fn known(d: Id) -> Option<Known> {
    is_a(d, DISK).then(|| with::<DiskObject, _>(d, |d| d.known.clone()))
}
#[derive(Default)]
struct Dissenter(u32, Option<String>);
fn dissenter(no: &No) -> Id {
    make(class(DISSENTER), Dissenter(no.0, Some(no.1.clone()).filter(|t| !t.is_empty())))
}

/// Where an app's functions are called.
#[derive(Clone)]
enum Place {
    Loop(Arc<runloop::Attached>),
    Queue(Arc<Queue>),
}
struct Queue(usize);
impl Drop for Queue {
    fn drop(&mut self) {
        sync::dispatch_release(self.0 as *mut c_void);
    }
}
impl Place {
    fn queue(q: *mut c_void) -> Place {
        sync::dispatch_retain(q);
        Place::Queue(Arc::new(Queue(q as usize)))
    }
    fn bring(&self, f: impl Fn() + Send + Sync + 'static) {
        let b = host_block(0, move |_| pooled(&f));
        match self {
            Place::Loop(l) => l.bring(b),
            Place::Queue(q) => work_blocks::dispatch_async(q.0 as *mut c_void, b),
        }
        block_release(b);
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum What {
    Comes,
    Goes,
    Changes,
    MayMount,
    MayUnmount,
    MayEject,
}
#[derive(Clone)]
struct Wish {
    id: u64,
    what: What,
    f: usize,
    info: usize,
    wanted: Held,
    /// The names of what an app wants to hear changes of; nothing is all.
    watched: Option<Vec<String>>,
    /// The disks that it was told of.
    told: HashSet<String>,
}
#[derive(Default)]
struct Session {
    place: Option<Place>,
    wishes: Vec<Wish>,
    /// What there was when it was last looked at.
    seen: Option<Vec<Known>>,
}
fn sessions() -> &'static Mutex<Vec<Weak>> {
    static S: OnceLock<Mutex<Vec<Weak>>> = OnceLock::new();
    S.get_or_init(Default::default)
}
fn live_sessions() -> Vec<Held> {
    let mut all = lock(sessions());
    all.retain(|s| !s.is_gone());
    all.iter().map(Weak::held).filter(|h| !h.get().is_null()).collect()
}
/// Looks at the disks, and has an app hear what is new to it.
fn refresh(session: &Held) {
    let new = all();
    look(session, new);
}
fn look(session: &Held, new: Vec<Known>) {
    let mut news: Vec<(u64, Known, Vec<&'static str>)> = Vec::new();
    // Its app's own objects are asked if they are equal, which is not done with the session shut.
    let (Some(place), wishes, old) = with::<Session, _>(session.get(), |s| (s.place.clone(), s.wishes.clone(), s.seen.clone())) else { return };
    let mut told: HashMap<u64, HashSet<String>> = HashMap::new();
    pooled(|| {
        for w in &wishes {
            let has = |all: &[Known], k: &Known| all.iter().any(|x| x.key == k.key);
            match w.what {
                What::Comes => {
                    let fit: Vec<&Known> = new.iter().filter(|k| k.fits(w.wanted.get())).collect();
                    news.extend(fit.iter().filter(|k| !w.told.contains(&k.key)).map(|k| (w.id, (*k).clone(), Vec::new())));
                    // One that no longer fits is new when it does again.
                    told.insert(w.id, fit.into_iter().map(|k| k.key.clone()).collect());
                }
                What::Goes => news.extend(old.iter().flatten().filter(|k| !has(&new, k) && k.fits(w.wanted.get())).map(|k| (w.id, k.clone(), Vec::new()))),
                What::Changes => {
                    for k in &new {
                        let Some(o) = old.iter().flatten().find(|o| o.key == k.key) else { continue };
                        let mut what = k.differs(o);
                        what.retain(|n| w.watched.as_ref().is_none_or(|w| w.iter().any(|x| x == n)));
                        if !what.is_empty() && (k.fits(w.wanted.get()) || o.fits(w.wanted.get())) {
                            news.push((w.id, k.clone(), what));
                        }
                    }
                }
                _ => {}
            }
        }
    });
    with::<Session, _>(session.get(), |s| {
        s.seen = Some(new);
        for w in &mut s.wishes {
            if let Some(t) = told.remove(&w.id) {
                w.told = t;
            }
        }
    });
    for (id, k, changed) in news {
        let session = Weak::new(session.get());
        place.bring(move || {
            let s = session.held();
            // It may have been taken back meanwhile.
            let Some(w) = (!s.get().is_null()).then(|| with::<Session, _>(s.get(), |s| s.wishes.iter().find(|w| w.id == id).cloned())).flatten() else { return };
            let d = disk_object(k.clone());
            match w.what {
                What::Changes => call_c(w.f, &[d as u64, array(changed.iter().map(|c| text(c)).collect()) as u64, w.info as u64]),
                _ => call_c(w.f, &[d as u64, w.info as u64]),
            };
        });
    }
}
fn watch() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        disks::on_change(|| {
            let new = all();
            live_sessions().iter().for_each(|s| look(s, new.clone()));
            tell_workspace();
        });
    });
}
/// Asks this app if something may be done with a disk, and says who is against it.
fn may(what: What, k: &Known) -> Result<(), No> {
    for s in live_sessions() {
        let (place, wishes) = with::<Session, _>(s.get(), |s| (s.place.clone(), s.wishes.iter().filter(|w| w.what == what).cloned().collect::<Vec<_>>()));
        let Some(place) = place else { continue };
        for w in wishes.into_iter().filter(|w| pooled(|| k.fits(w.wanted.get()))) {
            let (say, hear) = mpsc::channel();
            let (say, k) = (Mutex::new(say), k.clone());
            place.bring(move || {
                let no = call_c(w.f, &[disk_object(k.clone()) as u64, w.info as u64]) as Id;
                let answer = is_a(no, DISSENTER).then(|| with::<Dissenter, _>(no, |d| (d.0, d.1.clone().unwrap_or_default())));
                // What it gives is ours.
                obuntu_abi_darwin::sysctl::cf_release(no);
                let _ = lock(&say).send(answer);
            });
            // An app that does not answer is not waited for for ever.
            const PATIENCE: Duration = Duration::from_secs(10);
            if let Ok(Some(no)) = hear.recv_timeout(PATIENCE) {
                return Err(no);
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- Doing something with a disk

const SERVICE: &str = "org.freedesktop.UDisks2";
fn ask(bus: &Bus, path: &str, interface: &str, member: &str, body: Vec<Value>) -> Result<Vec<Value>, No> {
    bus.call_within(SERVICE, path, &format!("{SERVICE}.{interface}"), member, body, WRITING).map_err(|e| {
        let is = |t: &str| e.contains(t);
        let status = match () {
            _ if is("DeviceBusy") => BUSY,
            _ if is("NotMounted") => NOT_MOUNTED,
            _ if is("NotAuthorized") => NOT_PRIVILEGED,
            _ if is("NotSupported") => UNSUPPORTED,
            _ if is("UnknownObject") || is("UnknownMethod") => NOT_FOUND,
            _ if is("ServiceUnknown") => NOT_READY,
            _ => FAILED,
        };
        (status, e.split_once(": ").map_or(e.as_str(), |t| t.1).to_owned())
    })
}
/// What is not written yet goes to a slow stick first.
const WRITING: Duration = Duration::from_secs(600);
fn service() -> Result<Arc<Bus>, No> {
    crate::news::system().ok_or_else(|| (NOT_READY, "The system's service for disks cannot be reached".into()))
}
/// The service's name for a disk: `dm-0` is `dm_2d0`.
fn object_of(name: &str) -> String {
    let safe: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("_{b:02x}") }).collect();
    format!("/org/freedesktop/UDisks2/block_devices/{safe}")
}
fn property(bus: &Bus, path: &str, interface: &str, name: &str) -> Option<Value> {
    let body = vec![format!("{SERVICE}.{interface}").as_str().into(), name.into()];
    bus.call(SERVICE, path, "org.freedesktop.DBus.Properties", "Get", body).ok()?.into_iter().next()
}
/// The disk and all its parts.
fn with_parts(k: &Known) -> Vec<Known> {
    let mut all = vec![k.clone()];
    all.extend(disks::disks().iter().filter(|d| d.whole.as_ref() == Some(&k.key)).map(Known::of_disk));
    all
}
fn mount(k: &Known) -> Result<(), No> {
    may(What::MayMount, k)?;
    ask(&*service()?, &object_of(&k.key), "Filesystem", "Mount", vec![Value::table(vec![])]).map(|_| ())
}
fn unmount_one(bus: &Bus, k: &Known, force: bool) -> Result<(), No> {
    if k.key.starts_with('/') {
        return Err((UNSUPPORTED, "A place of another computer is left where it was mounted from".into()));
    }
    let how = if force { vec![("force", Value::Bool(true))] } else { vec![] };
    ask(bus, &object_of(&k.key), "Filesystem", "Unmount", vec![Value::table(how)]).map(|_| ())
}
fn unmount(k: &Known, whole: bool, force: bool, asked: bool) -> Result<(), No> {
    let all: Vec<Known> = if whole { with_parts(k) } else { vec![k.clone()] };
    let all: Vec<Known> = all.into_iter().filter(|k| k.at().is_some()).collect();
    if all.is_empty() {
        return if whole { Ok(()) } else { Err((NOT_MOUNTED, "It is not mounted".into())) };
    }
    if asked {
        all.iter().try_for_each(|k| may(What::MayUnmount, k))?;
    }
    let bus = service()?;
    for k in &all {
        workspace_notice("NSWorkspaceWillUnmountNotification", k);
        unmount_one(&bus, k, force)?;
    }
    Ok(())
}
fn eject(k: &Known, asked: bool) -> Result<(), No> {
    if asked {
        may(What::MayEject, k)?;
    }
    eject_by(&*service()?, k)
}
fn eject_by(bus: &Bus, k: &Known) -> Result<(), No> {
    let drive = property(bus, &object_of(&k.key), "Block", "Drive").and_then(|v| v.text().map(str::to_owned)).filter(|d| d != "/").ok_or((NOT_FOUND, "It is no disk that can be taken out".into()))?;
    let can = |what: &str| property(bus, &drive, "Drive", what).and_then(|v| v.number()) == Some(1);
    // A stick has no tray that opens; it is turned off, after which it can be pulled out.
    let member = match () {
        _ if can("Ejectable") => "Eject",
        _ if can("CanPowerOff") => "PowerOff",
        _ => return Err((UNSUPPORTED, "It cannot be taken out".into())),
    };
    ask(bus, &drive, "Drive", member, vec![Value::table(vec![])]).map(|_| ())
}
fn rename(k: &Known, name: &str) -> Result<(), No> {
    ask(&*service()?, &object_of(&k.key), "Filesystem", "SetLabel", vec![name.into(), Value::table(vec![])]).map(|_| ())
}
/// Does it on a thread of its own, and has the app hear how it went where its session is.
fn start(d: Id, f: usize, info: usize, work: impl FnOnce(&Known) -> Result<(), No> + Send + 'static) {
    let (Some(k), own) = (known(d), Held::new(d)) else { return };
    let session = with::<DiskObject, _>(d, |d| d.session.held());
    let place = if session.get().is_null() { None } else { with::<Session, _>(session.get(), |s| s.place.clone()) };
    let _ = obuntu_abi_darwin::gs_tls::spawn_named("disk", move || {
        let k = now(&k.key).unwrap_or(k);
        let done = pooled(|| work(&k));
        if f == 0 {
            return;
        }
        let place = place.unwrap_or_else(|| Place::queue(queues::dispatch_get_main_queue()));
        place.bring(move || {
            let no = done.as_ref().err().map_or(NIL, dissenter);
            call_c(f, &[own.get() as u64, no as u64, info as u64]);
        });
    });
}

// ---------------------------------------------------------------- What apps call

extern "C" fn new_session(_alloc: Id) -> Id {
    let s = objc_retain(make(class(SESSION), Session::default()));
    lock(sessions()).push(Weak::new(s));
    s
}
fn set_place(s: Id, p: Option<Place>) {
    if !is_a(s, SESSION) {
        return;
    }
    let starts = p.is_some();
    // What was there may be the last use of a queue.
    let _old = with::<Session, _>(s, |s| std::mem::replace(&mut s.place, p));
    if starts {
        watch();
        refresh(&Held::new(s));
    }
}
extern "C" fn schedule(s: Id, l: Id, mode: Id) {
    if !l.is_null() {
        set_place(s, Some(Place::Loop(Arc::new(runloop::attach(l, mode)))));
    }
}
extern "C" fn unschedule(s: Id, _l: Id, _mode: Id) {
    set_place(s, None);
}
extern "C" fn set_queue(s: Id, q: *mut c_void) {
    set_place(s, (!q.is_null()).then(|| Place::queue(q)));
}
fn wish(s: Id, what: What, wanted: Id, watched: Id, f: usize, info: usize) {
    if !is_a(s, SESSION) || f == 0 {
        return;
    }
    static LAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = LAST.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let watched = (!watched.is_null()).then(|| pooled(|| list(watched).into_iter().filter_map(string).collect()));
    with::<Session, _>(s, |s| s.wishes.push(Wish { id, what, f, info, wanted: Held::new(wanted), watched, told: HashSet::new() }));
    refresh(&Held::new(s));
}
extern "C" fn on_come(s: Id, wanted: Id, f: usize, info: usize) {
    wish(s, What::Comes, wanted, NIL, f, info);
}
extern "C" fn on_go(s: Id, wanted: Id, f: usize, info: usize) {
    wish(s, What::Goes, wanted, NIL, f, info);
}
extern "C" fn on_change(s: Id, wanted: Id, watched: Id, f: usize, info: usize) {
    wish(s, What::Changes, wanted, watched, f, info);
}
extern "C" fn on_mount(s: Id, wanted: Id, f: usize, info: usize) {
    wish(s, What::MayMount, wanted, NIL, f, info);
}
extern "C" fn on_unmount(s: Id, wanted: Id, f: usize, info: usize) {
    wish(s, What::MayUnmount, wanted, NIL, f, info);
}
extern "C" fn on_eject(s: Id, wanted: Id, f: usize, info: usize) {
    wish(s, What::MayEject, wanted, NIL, f, info);
}
extern "C" fn unregister(s: Id, f: usize, info: usize) {
    if is_a(s, SESSION) {
        let _gone: Vec<Wish> = with::<Session, _>(s, |s| {
            let (gone, kept) = std::mem::take(&mut s.wishes).into_iter().partition(|w| w.f == f && w.info == info);
            s.wishes = kept;
            gone
        });
    }
}

fn new_disk(session: Id, k: Option<Known>) -> Id {
    let Some(k) = k else { return NIL };
    let d = objc_retain(disk_object(k));
    if is_a(session, SESSION) {
        with::<DiskObject, _>(d, |d| d.session = Weak::new(session));
    }
    d
}
extern "C" fn from_name(_alloc: Id, s: Id, name: *const c_char) -> Id {
    if name.is_null() {
        return NIL;
    }
    let name = unsafe { CStr::from_ptr(name) }.to_string_lossy();
    new_disk(s, now(name.trim_start_matches("/dev/")))
}
extern "C" fn from_path(_alloc: Id, s: Id, url: Id) -> Id {
    let Some(p) = pooled(|| string(send(url, "path", &[]))) else { return NIL };
    let real = Path::new(&p).canonicalize().unwrap_or_else(|_| p.into());
    // Only the place itself is a volume, not what is in it.
    let v = disks::volume_of(&real).filter(|v| Path::new(&v.mount.at) == real);
    new_disk(s, v.and_then(|v| match &v.disk {
        Some(d) => Some(Known::of_disk(d)),
        None => (!v.is_local()).then(|| Known::of_place(&v.mount, &v.name)),
    }))
}
extern "C" fn from_media(_alloc: Id, s: Id, media: u32) -> Id {
    new_disk(s, obuntu_bridge_hid::disk_name(media).and_then(|n| now(&n)))
}
extern "C" fn name_of(d: Id) -> *const c_char {
    if !is_a(d, DISK) {
        return std::ptr::null();
    }
    with::<DiskObject, _>(d, |d| if d.name.is_empty() { std::ptr::null() } else { d.name.as_ptr() })
}
extern "C" fn description(d: Id) -> Id {
    // One that is gone is what it was.
    known(d).map_or(NIL, |k| pooled(|| objc_retain(now(&k.key).unwrap_or(k).description())))
}
extern "C" fn whole(d: Id) -> Id {
    let Some(k) = known(d) else { return NIL };
    if k.is_whole() {
        return objc_retain(d);
    }
    let session = with::<DiskObject, _>(d, |d| d.session.held());
    new_disk(session.get(), disks::disk(&k.key).and_then(|d| now(&d.whole?)))
}
extern "C" fn media(d: Id) -> u32 {
    known(d).map_or(0, |k| obuntu_bridge_hid::media(&k.key))
}
extern "C" fn options(d: Id) -> u32 {
    if is_a(d, DISK) { with::<DiskObject, _>(d, |d| d.options) } else { 0 }
}
extern "C" fn set_options(d: Id, which: u32, on: bool) -> i32 {
    if !is_a(d, DISK) {
        return BAD_ARGUMENT as i32;
    }
    with::<DiskObject, _>(d, |d| if on { d.options |= which } else { d.options &= !which });
    0
}

const WHOLE: u32 = 1;
const FORCE: u32 = 0x80000;
extern "C" fn mount_disk(d: Id, at: Id, how: u32, f: usize, info: usize) {
    let elsewhere = !at.is_null();
    start(d, f, info, move |k| match k {
        _ if elsewhere => Err((UNSUPPORTED, "The system says where a disk is mounted".into())),
        _ if how & WHOLE != 0 => with_parts(k).iter().filter(|k| k.at().is_none() && k.get("DAVolumeMountable") == Some(&Is(true))).try_for_each(mount),
        k => mount(k),
    });
}
extern "C" fn mount_disk_with(d: Id, at: Id, how: u32, f: usize, info: usize, _arguments: *const Id) {
    mount_disk(d, at, how, f, info);
}
extern "C" fn unmount_disk(d: Id, how: u32, f: usize, info: usize) {
    start(d, f, info, move |k| unmount(k, how & WHOLE != 0, how & FORCE != 0, true));
}
extern "C" fn eject_disk(d: Id, _how: u32, f: usize, info: usize) {
    start(d, f, info, |k| eject(k, true));
}
extern "C" fn rename_disk(d: Id, name: Id, _how: u32, f: usize, info: usize) {
    let name = string(name).unwrap_or_default();
    start(d, f, info, move |k| rename(k, &name));
}

/// Who has a disk for itself: the object it was claimed with, and whom to ask for it.
#[derive(Clone, Copy)]
struct Claim {
    by: usize,
    release: usize,
    info: usize,
}
fn claims() -> &'static Mutex<HashMap<String, Claim>> {
    static C: OnceLock<Mutex<HashMap<String, Claim>>> = OnceLock::new();
    C.get_or_init(Default::default)
}
extern "C" fn claim(d: Id, _how: u32, release: usize, release_info: usize, f: usize, info: usize) {
    let new = Claim { by: d as usize, release, info: release_info };
    start(d, f, info, move |k| {
        let had = lock(claims()).get(&k.key).copied().filter(|c| c.by != new.by);
        if let Some(c) = had {
            // Who has it may let it go, by giving no reason against that.
            let no = if c.release == 0 { dissenter(&(EXCLUSIVE, String::new())) } else { call_c(c.release, &[c.by as u64, c.info as u64]) as Id };
            if !no.is_null() {
                return Err((EXCLUSIVE, "Another part of this app has it".into()));
            }
        }
        lock(claims()).insert(k.key.clone(), new);
        Ok(())
    });
}
extern "C" fn is_claimed(d: Id) -> bool {
    known(d).is_some_and(|k| lock(claims()).contains_key(&k.key))
}
extern "C" fn unclaim(d: Id) {
    if let Some(k) = known(d) {
        let mut all = lock(claims());
        if all.get(&k.key).is_some_and(|c| c.by == d as usize) {
            all.remove(&k.key);
        }
    }
}

extern "C" fn new_dissenter(_alloc: Id, status: u32, why: Id) -> Id {
    pooled(|| objc_retain(dissenter(&(status, string(why).unwrap_or_default()))))
}
extern "C" fn status(d: Id) -> u32 {
    if is_a(d, DISSENTER) { with::<Dissenter, _>(d, |d| d.0) } else { 0 }
}
extern "C" fn status_text(d: Id) -> Id {
    if !is_a(d, DISSENTER) {
        return NIL;
    }
    with::<Dissenter, _>(d, |d| d.1.clone()).map_or(NIL, |t| text(&t))
}
extern "C" fn session_type() -> usize {
    TYPES[0].1
}
extern "C" fn disk_type() -> usize {
    TYPES[1].1
}

// ---------------------------------------------------------------- NSWorkspace and NSFileManager

fn workspace() -> Id {
    let w = class("NSWorkspace");
    if w.is_null() { NIL } else { send(w, "sharedWorkspace", &[]) }
}
fn workspace_notice(name: &'static str, k: &Known) {
    let (Some(at), Some(Text(title))) = (k.at().map(str::to_owned), k.get("DAVolumeName").cloned()) else { return };
    queues::on_main_queue(move || {
        pooled(|| {
            let info = send(class("NSMutableDictionary"), "dictionary", &[]);
            for (key, v) in [("NSDevicePath", text(&at)), ("NSWorkspaceVolumeURLKey", volumes::folder_url(Path::new(&at))), ("NSWorkspaceVolumeLocalizedNameKey", text(&title))] {
                send(info, "setObject:forKey:", &[v as usize, text(key) as usize]);
            }
            notify(name, workspace(), info);
        })
    });
}
/// What is mounted, as the app was told last; nothing until it wants to hear of that.
static MOUNTED: Mutex<Option<Vec<Known>>> = Mutex::new(None);
fn tell_workspace() {
    let new: Vec<Known> = all().into_iter().filter(|k| k.at().is_some()).collect();
    let mut last = lock(&MOUNTED);
    let Some(old) = last.as_mut().map(|o| std::mem::replace(o, new.clone())) else { return };
    drop(last);
    let has = |all: &[Known], k: &Known| all.iter().any(|x| x.at() == k.at());
    old.iter().filter(|k| !has(&new, k)).for_each(|k| workspace_notice("NSWorkspaceDidUnmountNotification", k));
    new.iter().filter(|k| !has(&old, k)).for_each(|k| workspace_notice("NSWorkspaceDidMountNotification", k));
}
/// An app listens to a notification.
fn wanted(name: &str) {
    match name {
        "NSWorkspaceDidMountNotification" | "NSWorkspaceDidUnmountNotification" | "NSWorkspaceWillUnmountNotification" => {
            let first = {
                let mut m = lock(&MOUNTED);
                let first = m.is_none();
                m.get_or_insert_with(|| all().into_iter().filter(|k| k.at().is_some()).collect());
                first
            };
            if first {
                watch();
            }
        }
        "NSWorkspaceWillSleepNotification" | "NSWorkspaceDidWakeNotification" => {
            static ONCE: std::sync::Once = std::sync::Once::new();
            ONCE.call_once(|| {
                power::on_sleep(|asleep| {
                    let name = if asleep { "NSWorkspaceWillSleepNotification" } else { "NSWorkspaceDidWakeNotification" };
                    // The computer waits for the app to have heard it, though not for long.
                    let (say, hear) = mpsc::channel();
                    queues::on_main_queue(move || {
                        pooled(|| notify(name, workspace(), NIL));
                        let _ = say.send(());
                    });
                    if asleep {
                        let _ = hear.recv_timeout(Duration::from_secs(2));
                    }
                });
            });
        }
        _ => {}
    }
}
/// Unmounts what is at a place, and has it taken out if it is a disk for that.
fn put_away(at: &str, all_parts: bool) -> Result<(), No> {
    let v = disks::volume_of(Path::new(at)).filter(|v| Path::new(&v.mount.at) == Path::new(at)).ok_or((NOT_FOUND, "There is no disk at that place".to_owned()))?;
    let Some(d) = v.disk else { return Err((UNSUPPORTED, "A place of another computer is left where it was mounted from".into())) };
    let whole = d.whole.as_deref().and_then(now).unwrap_or_else(|| Known::of_disk(&d));
    // The app that asks is not asked itself.
    unmount(&if all_parts { whole.clone() } else { Known::of_disk(&d) }, all_parts, false, false)?;
    let is_used = disks::disks().iter().any(|x| x.whole.as_ref() == Some(&whole.key) && x.mount.is_some());
    if d.removable && !is_used { eject(&whole, false) } else { Ok(()) }
}
fn error_of(at: &str, no: &No) -> Id {
    const VOLUME_BUSY: usize = 769;
    const CANNOT_UNMOUNT: usize = 768;
    let info = send(class("NSMutableDictionary"), "dictionary", &[]);
    for (k, v) in [("NSLocalizedDescription", no.1.as_str()), ("NSFilePath", at)] {
        send(info, "setObject:forKey:", &[text(v) as usize, text(k) as usize]);
    }
    send(class("NSError"), "errorWithDomain:code:userInfo:", &[text("NSCocoaErrorDomain") as usize, if no.0 == BUSY { VOLUME_BUSY } else { CANNOT_UNMOUNT }, info as usize])
}
extern "C-unwind" fn eject_url(_: Id, _: Sel, url: Id, error: *mut Id) -> bool {
    let at = string(send(url, "path", &[])).unwrap_or_default();
    let done = put_away(&at, true);
    if let (Err(no), false) = (&done, error.is_null()) {
        unsafe { *error = error_of(&at, no) };
    }
    done.is_ok()
}
extern "C-unwind" fn eject_path(_: Id, _: Sel, path: Id) -> bool {
    string(path).is_some_and(|p| put_away(&p, true).is_ok())
}
extern "C-unwind" fn unmount_url(_: Id, _: Sel, url: Id, how: usize, block: Id) {
    const ALL_PARTS: usize = 1;
    let (at, block) = (string(send(url, "path", &[])).unwrap_or_default(), keep_block(block));
    let _ = obuntu_abi_darwin::gs_tls::spawn_named("disk", move || {
        pooled(|| {
            let e = put_away(&at, how & ALL_PARTS != 0).err().map_or(NIL, |no| error_of(&at, &no));
            call(block.get(), &[e as u64]);
        });
    });
}
fn paths(which: impl Fn(&disks::Volume) -> bool) -> Id {
    array(disks::volumes().iter().filter(|v| v.is_shown() && which(v)).map(|v| text(&v.mount.at)).collect())
}
extern "C-unwind" fn local_paths(_: Id, _: Sel) -> Id {
    paths(|v| v.is_local())
}
extern "C-unwind" fn removable_paths(_: Id, _: Sel) -> Id {
    paths(|v| v.is_removable())
}
extern "C-unwind" fn about_place(_: Id, _: Sel, path: Id, removable: *mut bool, writable: *mut bool, unmountable: *mut bool, words: *mut Id, kind: *mut Id) -> bool {
    let Some(v) = string(path).and_then(|p| disks::volume_of(Path::new(&p))) else { return false };
    unsafe {
        for (to, is) in [(removable, v.is_removable()), (writable, !v.mount.read_only), (unmountable, v.mount.at != "/")] {
            if !to.is_null() {
                *to = is;
            }
        }
        for (to, t) in [(words, v.type_name()), (kind, disks::kind_name(&v.mount.kind))] {
            if !to.is_null() {
                *to = text(t);
            }
        }
    }
    true
}

pub fn register(syms: &mut HashMap<&'static str, usize>) {
    define::<Session>(SESSION, "NSObject");
    define::<DiskObject>(DISK, "NSObject");
    define::<Dissenter>(DISSENTER, "NSObject");
    TYPES.iter().for_each(|t| toll_free::add_type(t.0, t.1));
    methods(class("NSFileManager"), &[("unmountVolumeAtURL:options:completionHandler:", unmount_url as P)]);
    let w = class("NSWorkspace");
    if !w.is_null() {
        methods(w, &[
            ("unmountAndEjectDeviceAtURL:error:", eject_url as P),
            ("unmountAndEjectDeviceAtPath:", eject_path as P),
            ("mountedLocalVolumePaths", local_paths as P),
            ("mountedRemovableMedia", removable_paths as P),
            ("getFileSystemInfoForPath:isRemovable:isWritable:isUnmountable:description:type:", about_place as P),
        ]);
    }
    notifications::set_wanted(wanted);
    let functions: &[(&'static str, P)] = &[
        ("_DASessionGetTypeID", session_type as P),
        ("_DASessionCreate", new_session as P),
        ("_DASessionScheduleWithRunLoop", schedule as P),
        ("_DASessionUnscheduleFromRunLoop", unschedule as P),
        ("_DASessionSetDispatchQueue", set_queue as P),
        ("_DAApprovalSessionGetTypeID", session_type as P),
        ("_DAApprovalSessionCreate", new_session as P),
        ("_DAApprovalSessionScheduleWithRunLoop", schedule as P),
        ("_DAApprovalSessionUnscheduleFromRunLoop", unschedule as P),
        ("_DARegisterDiskAppearedCallback", on_come as P),
        ("_DARegisterDiskDisappearedCallback", on_go as P),
        ("_DARegisterDiskDescriptionChangedCallback", on_change as P),
        ("_DARegisterDiskMountApprovalCallback", on_mount as P),
        ("_DARegisterDiskUnmountApprovalCallback", on_unmount as P),
        ("_DARegisterDiskEjectApprovalCallback", on_eject as P),
        ("_DAUnregisterCallback", unregister as P),
        ("_DAUnregisterApprovalCallback", unregister as P),
        ("_DADiskGetTypeID", disk_type as P),
        ("_DADiskCreateFromBSDName", from_name as P),
        ("_DADiskCreateFromIOMedia", from_media as P),
        ("_DADiskCreateFromVolumePath", from_path as P),
        ("_DADiskGetBSDName", name_of as P),
        ("_DADiskCopyDescription", description as P),
        ("_DADiskCopyWholeDisk", whole as P),
        ("_DADiskCopyIOMedia", media as P),
        ("_DADiskGetOptions", options as P),
        ("_DADiskSetOptions", set_options as P),
        ("_DADiskMount", mount_disk as P),
        ("_DADiskMountWithArguments", mount_disk_with as P),
        ("_DADiskUnmount", unmount_disk as P),
        ("_DADiskEject", eject_disk as P),
        ("_DADiskRename", rename_disk as P),
        ("_DADiskClaim", claim as P),
        ("_DADiskIsClaimed", is_claimed as P),
        ("_DADiskUnclaim", unclaim as P),
        ("_DADissenterCreate", new_dissenter as P),
        ("_DADissenterGetStatus", status as P),
        ("_DADissenterGetStatusString", status_text as P),
    ];
    syms.extend(functions.iter().map(|&(n, f)| (n, f as usize)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use obuntu_abi_darwin::sysctl::cf_release;
    use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

    fn stick(name: &str, at: Option<&str>) -> Disk {
        let mount = at.map(|a| Mount { at: a.into(), kind: "vfat".into(), from: format!("/dev/{name}"), read_only: false, device: "8:17".into() });
        Disk { name: name.into(), whole: Some("sdq".into()), removable: true, writable: true, protocol: "USB", kind: "vfat".into(), label: "My Stick".into(), id: "9348-4BD3".into(), mount, ..Disk::default() }
    }
    static CAME: AtomicU32 = AtomicU32::new(0);
    static WENT: AtomicU32 = AtomicU32::new(0);
    static CHANGED: AtomicU32 = AtomicU32::new(0);
    extern "C" fn came(d: Id, info: usize) {
        assert_eq!((unsafe { CStr::from_ptr(name_of(d)) }, info), (c"sdq1", 5));
        CAME.fetch_add(1, SeqCst);
    }
    extern "C" fn went(_d: Id, _info: usize) {
        WENT.fetch_add(1, SeqCst);
    }
    extern "C" fn changed(_d: Id, what: Id, _info: usize) {
        assert_eq!(list(what).into_iter().filter_map(string).collect::<Vec<_>>(), ["DAVolumePath"]);
        CHANGED.fetch_add(1, SeqCst);
    }
    extern "C" fn against(_d: Id, _info: usize) -> Id {
        new_dissenter(NIL, BUSY, text("not now"))
    }
    #[test]
    fn a_session_hears_of_a_stick() {
        obuntu_abi_foundation::init_foundation_classes();
        register(&mut HashMap::new());
        pooled(|| {
            let s = new_session(NIL);
            let q = queues::dispatch_queue_create(c"disks".as_ptr(), std::ptr::null());
            let table = send(class("NSMutableDictionary"), "dictionary", &[]);
            for (k, v) in [("DAVolumeName", text("My Stick")), ("DAMediaRemovable", send(class("NSNumber"), "numberWithBool:", &[1])), ("DAVolumeUUID", Mark(disks::id_of("9348-4BD3").unwrap()).object())] {
                send(table, "setObject:forKey:", &[v as usize, text(k) as usize]);
            }
            on_come(s, table, came as *const () as usize, 5);
            on_go(s, table, went as *const () as usize, 0);
            on_change(s, NIL, array(vec![text("DAVolumePath")]), changed as *const () as usize, 0);
            on_unmount(s, table, against as *const () as usize, 0);
            // Not by its way in, so that no disk of this computer plays a part.
            with::<Session, _>(s, |s| (s.place, s.seen) = (Some(Place::queue(q)), Some(vec![])));
            let own = Held::new(s);
            let heard = || {
                extern "C" fn nothing(_: *mut c_void) {}
                queues::dispatch_sync_f(q, std::ptr::null_mut(), nothing);
                (CAME.load(SeqCst), CHANGED.load(SeqCst), WENT.load(SeqCst))
            };
            let (off, on) = (Known::of_disk(&stick("sdq1", None)), Known::of_disk(&stick("sdq1", Some("/media/me/My Stick"))));
            let other = Known::of_disk(&Disk { name: "sdr".into(), ..Disk::default() });
            look(&own, vec![other.clone(), off.clone()]);
            assert_eq!(heard(), (1, 0, 0));
            look(&own, vec![other.clone(), on.clone()]);
            assert_eq!(heard(), (1, 1, 0));
            look(&own, vec![other.clone(), on.clone()]);
            assert_eq!(heard(), (1, 1, 0));
            assert_eq!(may(What::MayUnmount, &on), Err((BUSY, "not now".into())));
            assert_eq!(may(What::MayUnmount, &other), Ok(()));
            assert_eq!(may(What::MayEject, &on), Ok(()));
            look(&own, vec![other]);
            assert_eq!(heard(), (1, 1, 1));
            unregister(s, came as *const () as usize, 5);
            look(&own, vec![on.clone()]);
            assert_eq!(heard(), (1, 1, 1));
            let d = on.description();
            let url = send(d, "objectForKey:", &[text("DAVolumePath") as usize]);
            assert_eq!(string(send(url, "path", &[])).as_deref(), Some("/media/me/My Stick"));
            assert_eq!(string(send(d, "objectForKey:", &[text("DAVolumeKind") as usize])).as_deref(), Some("msdos"));
            set_place(s, None);
            cf_release(s);
        });
        assert_eq!(["sda", "sdb", "sdaa", "nvme1n1", "dm-3", "mmcblk0"].map(unit), [0, 1, 26, 1, 3, 0]);
        assert_eq!(object_of("dm-0"), "/org/freedesktop/UDisks2/block_devices/dm_2d0");
    }
    /// By a service of the test's own: nothing here may touch a disk of this computer.
    #[test]
    fn the_service_is_asked_as_it_wants_it() {
        let t = crate::bus::TestBus::new();
        let (theirs, ours) = (Bus::connect(&t.1).unwrap(), Bus::connect(&t.1).unwrap());
        assert!(theirs.own(SERVICE));
        let asked = Arc::new(Mutex::new(Vec::new()));
        for path in [object_of("sdq1"), object_of("sdq"), "/drive".to_owned()] {
            let asked = asked.clone();
            theirs.serve(&path, move |m| {
                if m.member == "Get" {
                    let name = m.body[1].text()?.to_owned();
                    return Some(vec![if name == "Drive" { Value::Path("/drive".into()) } else { Value::Bool(name == "CanPowerOff") }.variant()]);
                }
                asked.lock().unwrap().push(format!("{}.{} {:?}", m.interface, m.member, m.body[0].get("force").and_then(Value::number)));
                (m.interface != "org.freedesktop.UDisks2.Filesystem" || m.path.ends_with("sdq1")).then(Vec::new)
            });
        }
        let part = Known::of_disk(&stick("sdq1", Some("/media/me/My Stick")));
        let whole = Known::of_disk(&Disk { name: "sdq".into(), ..Disk::default() });
        assert_eq!(unmount_one(&ours, &part, true), Ok(()));
        assert_eq!(unmount_one(&ours, &whole, false).unwrap_err().0, NOT_FOUND);
        assert_eq!(eject_by(&ours, &whole), Ok(()));
        assert_eq!(eject_by(&ours, &Known { key: "none".into(), facts: vec![] }).unwrap_err().0, NOT_FOUND);
        assert_eq!(*asked.lock().unwrap(), ["org.freedesktop.UDisks2.Filesystem.Unmount Some(1)", "org.freedesktop.UDisks2.Filesystem.Unmount None", "org.freedesktop.UDisks2.Drive.PowerOff None"]);
    }
    #[test]
    fn the_root_is_a_disk() {
        obuntu_abi_foundation::init_foundation_classes();
        register(&mut HashMap::new());
        pooled(|| {
            let s = new_session(NIL);
            let d = from_path(NIL, s, volumes::folder_url(Path::new("/")));
            // In a container it is on none.
            if !d.is_null() {
                let all = description(d);
                let at = send(all, "objectForKey:", &[text("DAVolumePath") as usize]);
                assert_eq!(string(send(at, "path", &[])).as_deref(), Some("/"));
                let again = from_name(NIL, s, name_of(d));
                assert!(!again.is_null() && !is_claimed(d));
                let w = whole(d);
                assert!(known(w).unwrap().is_whole());
                [all, again, w, d].into_iter().for_each(|o| cf_release(o));
            }
            assert!(from_path(NIL, s, volumes::folder_url(Path::new("/usr"))).is_null());
            assert!(from_name(NIL, s, c"nothing9".as_ptr()).is_null());
            cf_release(s);
        });
    }
}
