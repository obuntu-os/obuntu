//! NSAppearance. Light or dark follows Obuntu's current theme
//! (`~/.config/obuntu/current/shell.json` "appearance", else the theme.toml of
//! `~/.local/state/obuntu/current-theme`; Obuntu's default is dark).

use super::support::*;
use crate::frameworks::objc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

static SYSTEM: OnceLock<bool> = OnceLock::new();
static APP_APPEARANCE: AtomicU64 = AtomicU64::new(0);
thread_local! {
    static DRAWING: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn system_dark() -> bool {
    *SYSTEM.get_or_init(|| {
        let home = std::env::var("HOME").unwrap_or_default();
        if let Ok(t) = std::fs::read_to_string(format!("{home}/.config/obuntu/current/shell.json")) {
            if t.contains("\"appearance\": \"light\"") || t.contains("\"appearance\":\"light\"") {
                return false;
            }
            if t.contains("\"appearance\"") {
                return true;
            }
        }
        let theme = std::fs::read_to_string(format!("{home}/.local/state/obuntu/current-theme")).unwrap_or_default();
        let theme = theme.trim();
        if !theme.is_empty() {
            for p in [format!("/usr/share/obuntu/themes/{theme}/theme.toml"), format!("{home}/.config/obuntu/themes/{theme}/theme.toml")] {
                if let Ok(text) = std::fs::read_to_string(&p) {
                    for line in text.lines() {
                        if let Some(rest) = line.trim().strip_prefix("appearance") {
                            return rest.trim().trim_start_matches('=').trim().trim_matches('"') != "light";
                        }
                    }
                }
            }
        }
        true
    })
}

#[derive(Default)]
struct ApState {
    name: String,
}

fn make(name: &str) -> u64 {
    static CACHE: Mutex<Vec<(String, u64)>> = Mutex::new(Vec::new());
    let mut g = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, o)) = g.iter().find(|(n, _)| n == name) {
        return *o;
    }
    let obj = unsafe { objc::msg_send(class("NSAppearance"), "alloc", &[]) };
    if let Some(s) = st::<ApState>(obj) {
        s.name = name.to_string();
    }
    g.push((name.to_string(), obj));
    obj
}

fn name_of(obj: u64) -> String {
    st_get::<ApState>(obj).map(|s| s.name.clone()).unwrap_or_else(|| if system_dark() { "NSAppearanceNameDarkAqua".into() } else { "NSAppearanceNameAqua".into() })
}

fn dark_name(n: &str) -> bool {
    n.contains("Dark")
}

/// The system appearance object (from the Obuntu theme).
pub fn system() -> u64 {
    make(if system_dark() { "NSAppearanceNameDarkAqua" } else { "NSAppearanceNameAqua" })
}
/// NSApp.effectiveAppearance.
pub fn app_effective() -> u64 {
    let a = APP_APPEARANCE.load(Ordering::SeqCst);
    if a != 0 { a } else { system() }
}
pub fn set_app_appearance(a: u64) {
    APP_APPEARANCE.store(a, Ordering::SeqCst);
}
/// The appearance drawing currently resolves against.
pub fn current() -> u64 {
    let d = DRAWING.with(|c| c.get());
    if d != 0 { d } else { app_effective() }
}
pub fn is_dark() -> bool {
    dark_name(&name_of(current()))
}

pub fn register() {
    let _ = root("NSAppearance")
        .meta("appearanceNamed:", a_named as *const (), "@@:@")
        .meta("currentAppearance", a_current as *const (), "@@:")
        .meta("currentDrawingAppearance", a_current as *const (), "@@:")
        .meta("setCurrentAppearance:", a_set_current as *const (), "v@:@")
        .inst("initWithAppearanceNamed:bundle:", a_init_named as *const (), "@@:@@")
        .inst("name", a_name as *const (), "@@:")
        .inst("bestMatchFromAppearancesWithNames:", a_best as *const (), "@@:@")
        .inst("allowsVibrancy", ret_no as *const (), "B@:")
        .inst("performAsCurrentDrawingAppearance:", a_perform as *const (), "v@:@?")
        .inst("isEqual:", a_equal as *const (), "B@:@");
}

unsafe extern "C" fn a_named(_: u64, _: u64, name: u64) -> u64 {
    let n = text(name);
    if n.is_empty() { 0 } else { make(&n) }
}
unsafe extern "C" fn a_init_named(_: u64, _: u64, name: u64, _bundle: u64) -> u64 {
    let n = text(name);
    let o = make(if n.is_empty() { "NSAppearanceNameAqua" } else { &n });
    retain_obj(o);
    o
}
unsafe extern "C" fn a_current(_: u64, _: u64) -> u64 { current() }
unsafe extern "C" fn a_set_current(_: u64, _: u64, a: u64) {
    DRAWING.with(|c| c.set(a));
}
unsafe extern "C" fn a_name(this: u64, _: u64) -> u64 { ns(&name_of(this)) }
unsafe extern "C" fn a_best(this: u64, _: u64, names: u64) -> u64 {
    let me = name_of(this);
    let n = unsafe { objc::msg_send(names, "count", &[]) };
    let want_dark = dark_name(&me);
    let mut first = 0;
    for i in 0..n {
        let s = unsafe { objc::msg_send(names, "objectAtIndex:", &[i]) };
        let t = text(s);
        if t == me {
            return s;
        }
        if first == 0 && dark_name(&t) == want_dark {
            first = s;
        }
    }
    first
}
unsafe extern "C" fn a_perform(this: u64, _: u64, block: u64) {
    let old = DRAWING.with(|c| c.replace(this));
    super::call_block0(block);
    DRAWING.with(|c| c.set(old));
}
unsafe extern "C" fn a_equal(this: u64, _: u64, o: u64) -> u64 { yes(this == o || (o != 0 && is_kind(o, "NSAppearance") && name_of(o) == name_of(this))) }
