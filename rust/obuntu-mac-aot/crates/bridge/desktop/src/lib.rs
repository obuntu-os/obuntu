//! Notifications, what is playing and what apps tell each other, on the desktop's own services.

pub mod bus;
mod disks;
mod login;
pub mod news;
mod playing;
pub mod portal;
mod posts;
mod services;
mod sharing;
mod shortcuts;
mod tray;
mod user_notifications;
mod old_notifications;

use obuntu_abi_foundation::strings::nsstring_from_str;
use obuntu_abi_foundation::support::*;
use std::collections::HashMap;

fn of_bundle(m: &str) -> Option<String> {
    string(send(send(class("NSBundle"), "mainBundle", &[]), m, &[]))
}
fn info(key: &str) -> Option<String> {
    let bundle = send(class("NSBundle"), "mainBundle", &[]);
    string(send(bundle, "objectForInfoDictionaryKey:", &[text(key) as usize])).filter(|s| !s.is_empty())
}
/// The app's identifier.
fn app_id() -> String {
    of_bundle("bundleIdentifier").unwrap_or_else(|| "org.obuntu.mac".into())
}
fn app_name() -> String {
    info("CFBundleDisplayName").or_else(|| info("CFBundleName")).unwrap_or_else(|| std::env::args().next().and_then(|a| Some(a.rsplit('/').next()?.to_owned())).unwrap_or_default())
}
/// The icon its launcher has, by name or file; none if it has no launcher.
fn app_icon() -> String {
    let home = std::env::var("XDG_DATA_HOME").or_else(|_| std::env::var("HOME").map(|h| h + "/.local/share")).unwrap_or_default();
    let entry = std::fs::read_to_string(format!("{home}/applications/obuntu-mac-aot-{}.desktop", app_id())).unwrap_or_default();
    entry.lines().find_map(|l| l.strip_prefix("Icon=")).unwrap_or_default().to_owned()
}
fn application() -> Id {
    let c = class("NSApplication");
    if c.is_null() { NIL } else { send(c, "sharedApplication", &[]) }
}
fn is_active() -> bool {
    asks(application(), "isActive", &[])
}
/// What the desktop gave for the person's last click on something the app said.
static TOKEN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
/// Shows the app's windows, as a click on what it said does.
fn activate() {
    let token = TOKEN.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(t) = token {
        obuntu_bridge_appkit::focus::bring_to_front(&t);
    }
    send(application(), "activateIgnoringOtherApps:", &[1]);
}

/// Gives names their texts, as globals that hold a string.
fn constants(syms: &mut HashMap<&'static str, usize>, all: &[(&'static str, &str)]) {
    for &(symbol, value) in all {
        let place: &'static usize = Box::leak(Box::new(nsstring_from_str(value) as usize));
        syms.insert(symbol, place as *const usize as usize);
    }
}
fn publish(syms: &mut HashMap<&'static str, usize>, classes: &[&'static str]) {
    for name in classes {
        let c = class(name);
        assert!(!c.is_null(), "{name}");
        let of = |c: Id| obuntu_abi_objc::runtime::object_getClass(c) as usize;
        syms.insert(Box::leak(format!("_OBJC_CLASS_$_{name}").into_boxed_str()), c as usize);
        syms.insert(Box::leak(format!("_OBJC_METACLASS_$_{name}").into_boxed_str()), of(c));
    }
}

pub fn register_symbols(syms: &mut HashMap<&'static str, usize>) {
    obuntu_abi_foundation::init_foundation_classes();
    login::register(syms);
    disks::register(syms);
    news::register(syms);
    user_notifications::register(syms);
    old_notifications::register(syms);
    playing::register(syms);
    shortcuts::register(syms);
    sharing::register(syms);
    services::register(syms);
    tray::register(syms);
}

#[cfg(test)]
mod tests;
