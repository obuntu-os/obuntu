//! What apps tell each other by name, and what macOS tells them all: that the screen was locked,
//! that the theme is another, that the clock is in another zone.

use crate::bus::{Bus, Value};
use crate::posts::later;
use obuntu_abi_darwin::{notify, queues};
use obuntu_abi_foundation::notifications;
use obuntu_abi_foundation::support::*;
use obuntu_bridge_appkit::appearance;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Ours: every Mac app here listens to it.
const BETWEEN: &str = "org.obuntu.mac.Between";
const PATH: &str = "/org/obuntu/mac/Between";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const LOGIN: &str = "org.freedesktop.login1";
const LOGIN_SESSION: &str = "org.freedesktop.login1.Session";
const THEME: &str = "AppleInterfaceThemeChangedNotification";
const LOCKED: &str = "com.apple.screenIsLocked";
const UNLOCKED: &str = "com.apple.screenIsUnlocked";

fn once(what: &'static str) -> bool {
    static DONE: Mutex<Option<HashSet<&'static str>>> = Mutex::new(None);
    DONE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert(what)
}

fn listen() {
    if !once("between") {
        return;
    }
    later(|| {
        let Some(bus) = Bus::session() else { return };
        let _ = bus.hear(BETWEEN, |m| {
            let part = |i: usize| m.body.get(i).and_then(Value::text);
            // This app told itself already.
            if m.body.last().and_then(Value::number) == Some(std::process::id() as i64) {
                return;
            }
            let (Some(name), some) = (part(0), |i: usize| m.body.get(i).and_then(|v| v.items().first()).and_then(Value::text)) else { return };
            match m.member.as_str() {
                "Name" => notify::heard(name),
                "Notification" => notifications::heard(name, some(1), some(2), false),
                _ => {}
            }
        });
    });
}
fn carry(name: &str, object: Option<&str>, info: Option<&str>) -> bool {
    let maybe = |t: Option<&str>| Value::strings(&t.into_iter().collect::<Vec<_>>());
    let body = vec![name.into(), maybe(object), maybe(info), Value::U32(std::process::id())];
    later(move || {
        if let Some(bus) = Bus::session() {
            bus.signal(PATH, BETWEEN, "Notification", body);
        }
    });
    true
}
fn carry_name(name: &str) {
    let body = vec![name.into(), Value::U32(std::process::id())];
    later(move || {
        if let Some(bus) = Bus::session() {
            bus.signal(PATH, BETWEEN, "Name", body);
        }
    });
}
fn wanted(name: &str) {
    listen();
    match name {
        LOCKED | UNLOCKED if once("lock") => later(watch_lock),
        THEME if once("theme") => later(watch_theme),
        _ => {}
    }
}
fn wanted_name(name: &str) {
    listen();
    if name == "com.apple.system.timezone" && once("zone") {
        later(|| {
            let Some(bus) = system() else { return };
            let _ = bus.hear(PROPERTIES, |m| {
                if m.path == "/org/freedesktop/timedate1" && m.body.get(1).is_some_and(|c| c.get("Timezone").is_some()) {
                    notify::heard("com.apple.system.timezone");
                }
            });
            std::mem::forget(bus);
        });
    }
}

const SETTINGS: &str = "org.freedesktop.portal.Settings";
const LOOK: (&str, &str) = ("org.freedesktop.appearance", "color-scheme");
const PREFERS_DARK: i64 = 1;
fn dark_is_now(dark: bool) {
    queues::on_main_queue(move || {
        pooled(|| appearance::desktop_changed(dark));
        notifications::heard(THEME, None, None, false);
    });
}
fn watch_theme() {
    let Some(bus) = Bus::session() else { return };
    let _ = bus.hear(SETTINGS, |m| {
        let part = |i: usize| m.body.get(i).and_then(Value::text);
        if (part(0), part(1)) == (Some(LOOK.0), Some(LOOK.1)) {
            if let Some(n) = m.body.get(2).and_then(Value::number) {
                dark_is_now(n == PREFERS_DARK);
            }
        }
    });
}
/// Whether the desktop is dark, and has the app hear when that changes.
fn is_dark() -> Option<bool> {
    let (tell, hear) = std::sync::mpsc::channel();
    let ask = move || {
        if once("theme") {
            watch_theme();
        }
        let ask = |member: &str| Bus::session()?.call("org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop", SETTINGS, member, vec![LOOK.0.into(), LOOK.1.into()]).ok()?.first()?.number();
        // The first is newer.
        let Some(n) = ask("ReadOne").or_else(|| ask("Read")) else { return };
        if tell.send(n == PREFERS_DARK).is_err() {
            // The app went on without it.
            dark_is_now(n == PREFERS_DARK);
        }
    };
    const PATIENCE: Duration = Duration::from_secs(1);
    obuntu_abi_darwin::gs_tls::spawn_named("theme", ask).ok()?;
    hear.recv_timeout(PATIENCE).ok()
}

/// The computer's own bus, not the desktop's.
pub fn system() -> Option<Arc<Bus>> {
    let address = std::env::var("DBUS_SYSTEM_BUS_ADDRESS").unwrap_or("unix:path=/run/dbus/system_bus_socket".into());
    Bus::connect(&address).ok()
}

/// Who says that the screen is locked: the login service, the desktop, or a lock screen that is
/// running, which some desktops leave at.
#[derive(Default)]
struct Locks {
    login: bool,
    desktop: bool,
    program: bool,
    told: bool,
}
static LOCKS: Mutex<Locks> = Mutex::new(Locks { login: false, desktop: false, program: false, told: false });
/// Notes what one of them says, and tells the apps if that changes it.
fn lock(f: impl FnOnce(&mut Locks)) {
    let changed = {
        let mut l = LOCKS.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut l);
        let now = l.login || l.desktop || l.program;
        (std::mem::replace(&mut l.told, now) != now).then_some(now)
    };
    if let Some(now) = changed {
        extern "C" {
            fn getuid() -> u32;
        }
        let who = unsafe { getuid() }.to_string();
        notifications::heard(if now { LOCKED } else { UNLOCKED }, Some(&who), None, true);
    }
}
/// Whether the screen is locked, as far as it is known.
pub fn is_locked() -> bool {
    if once("lock") {
        later(watch_lock);
    }
    LOCKS.lock().unwrap_or_else(|e| e.into_inner()).told
}

fn watch_lock() {
    if let Some(bus) = Bus::session() {
        let _ = bus.hear("org.freedesktop.ScreenSaver", |m| {
            if let ("ActiveChanged", Some(on)) = (m.member.as_str(), m.body.first().and_then(Value::number)) {
                lock(|l| l.desktop = on != 0);
            }
        });
    }
    if let Some(bus) = system() {
        // This program may not be of the session itself; its person's screen is.
        let ask = |path: &str, of: &str, what: &str| bus.call(LOGIN, path, PROPERTIES, "Get", vec![of.into(), what.into()]).ok().and_then(|b| b.into_iter().next());
        let session = ask("/org/freedesktop/login1/user/self", "org.freedesktop.login1.User", "Display").and_then(|v| Some(v.items().get(1)?.text()?.to_owned()));
        if let Some(path) = session {
            let own = path.clone();
            let _ = bus.hear(PROPERTIES, move |m| {
                if m.path == own && m.body.first().and_then(Value::text) == Some(LOGIN_SESSION) {
                    if let Some(on) = m.body.get(1).and_then(|c| c.get("LockedHint")).and_then(Value::number) {
                        lock(|l| l.login = on != 0);
                    }
                }
            });
            let now = ask(&path, LOGIN_SESSION, "LockedHint").and_then(|v| v.number()) == Some(1);
            lock(|l| l.login = now);
            // It is listened to for as long as the app runs.
            std::mem::forget(bus);
        }
    }
    static RUNS: AtomicBool = AtomicBool::new(false);
    if RUNS.swap(true, Ordering::AcqRel) {
        return;
    }
    let _ = obuntu_abi_darwin::gs_tls::spawn_named("lock watch", || {
        const EVERY: Duration = Duration::from_secs(3);
        let mut others = Seen::new();
        loop {
            let now = lock_screen_runs(std::path::Path::new("/proc"), &mut others);
            lock(|l| l.program = now);
            std::thread::sleep(EVERY);
        }
    });
}
/// How often each process was seen to be something else.
type Seen = std::collections::HashMap<u32, u8>;
/// Whether a program that locks the screen is running, for this person.
fn lock_screen_runs(processes: &std::path::Path, others: &mut Seen) -> bool {
    use std::os::unix::fs::MetadataExt;
    const PROGRAMS: [&str; 5] = ["hyprlock", "swaylock", "gtklock", "waylock", "i3lock"];
    // A process has the name of its parent until it becomes its own program, so it is looked at more than once.
    const ENOUGH: u8 = 3;
    let me = std::fs::metadata("/proc/self").map(|m| m.uid()).unwrap_or(u32::MAX);
    let mut runs = false;
    let mut still = Seen::with_capacity(others.len());
    for pid in std::fs::read_dir(processes).into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok()) {
        let times = others.get(&pid).copied().unwrap_or(0);
        if times < ENOUGH {
            let at = processes.join(pid.to_string());
            let name = std::fs::read_to_string(at.join("comm")).unwrap_or_default();
            if PROGRAMS.contains(&name.trim_end()) && std::fs::metadata(&at).is_ok_and(|m| m.uid() == me) {
                runs = true;
                continue;
            }
        }
        still.insert(pid, (times + 1).min(ENOUGH));
    }
    *others = still;
    runs
}

/// `CGSessionCopyCurrentDictionary`: who sits at the screen, and whether it is locked.
extern "C" fn session() -> Id {
    extern "C" {
        fn getuid() -> u32;
    }
    let all = send(class("NSMutableDictionary"), "dictionary", &[]);
    let put = |k: &str, v: Id| {
        send(all, "setObject:forKey:", &[v as usize, text(k) as usize]);
    };
    let yes = || send(class("NSNumber"), "numberWithBool:", &[1]);
    let name = obuntu_abi_foundation::system::ns_user_name() as Id;
    put("kCGSSessionUserNameKey", name);
    put("kCGSessionLongUserNameKey", obuntu_abi_foundation::system::ns_full_user_name() as Id);
    put("kCGSSessionUserIDKey", send(class("NSNumber"), "numberWithUnsignedInt:", &[unsafe { getuid() } as usize]));
    put("kCGSSessionOnConsoleKey", yes());
    put("kCGSessionLoginDoneKey", yes());
    if is_locked() {
        put("CGSSessionScreenIsLocked", yes());
    }
    objc_retain(all)
}

pub fn register(syms: &mut std::collections::HashMap<&'static str, usize>) {
    syms.insert("_CGSessionCopyCurrentDictionary", session as *const () as usize);
    appearance::set_source(is_dark);
    notifications::set_carrier(carry, wanted);
    notify::set_carrier(carry_name, wanted_name);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_screen_is_noticed() {
        let dir = std::env::temp_dir().join(format!("news-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("12")).unwrap();
        std::fs::write(dir.join("12/comm"), "hyprland\n").unwrap();
        assert!(!lock_screen_runs(&dir, &mut Seen::new()));
        std::fs::create_dir_all(dir.join("13")).unwrap();
        std::fs::write(dir.join("13/comm"), "hyprlock\n").unwrap();
        assert!(lock_screen_runs(&dir, &mut Seen::new()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
