//! Camera / microphone / screen access: the user decides in Obuntu's own form (obuntu-form),
//! once per app (bundle identifier) and kind; the answer is remembered in
//! ~/.config/obuntu-mac/privacy.  Never zenity or a GNOME dialog.

use super::util::lock;
use crate::frameworks::corefoundation::cf::bridge;
use std::process::{Command, Stdio};
use std::sync::Mutex;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Camera,
    Microphone,
    Screen,
    Location,
    Notifications,
}

impl Kind {
    fn key(self) -> &'static str {
        match self {
            Kind::Camera => "camera",
            Kind::Microphone => "microphone",
            Kind::Screen => "screen",
            Kind::Location => "location",
            Kind::Notifications => "notifications",
        }
    }
    fn noun(self) -> &'static str {
        match self {
            Kind::Camera => "your camera",
            Kind::Microphone => "your microphone",
            Kind::Screen => "your screen",
            Kind::Location => "your location",
            Kind::Notifications => "desktop notifications",
        }
    }
}

/// AVAuthorizationStatus
pub const NOT_DETERMINED: i64 = 0;
pub const RESTRICTED: i64 = 1;
pub const DENIED: i64 = 2;
pub const AUTHORIZED: i64 = 3;

fn path() -> std::path::PathBuf {
    let base = std::env::var("OBUNTU_MAC_PRIVACY_FILE").map(std::path::PathBuf::from).unwrap_or_else(|_| {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
        let cfg = std::env::var("XDG_CONFIG_HOME").unwrap_or_else(|_| format!("{home}/.config"));
        std::path::PathBuf::from(cfg).join("obuntu-mac/privacy")
    });
    base
}

pub fn app_id() -> String {
    bridge::bundle_identifier_string().unwrap_or_else(|| {
        std::env::args().next().and_then(|a| std::path::Path::new(&a).file_name().map(|f| f.to_string_lossy().into_owned())).unwrap_or_else(|| "unknown".into())
    })
}

static FILE_LOCK: Mutex<()> = Mutex::new(());

fn read_all() -> Vec<(String, String, bool)> {
    let Ok(t) = std::fs::read_to_string(path()) else { return Vec::new() };
    t.lines()
        .filter_map(|l| {
            let mut p = l.split('\t');
            Some((p.next()?.to_string(), p.next()?.to_string(), p.next()? == "allow"))
        })
        .collect()
}

pub fn remembered(kind: Kind) -> Option<bool> {
    let _g = lock(&FILE_LOCK);
    let id = app_id();
    read_all().into_iter().find(|(a, k, _)| *a == id && k == kind.key()).map(|(_, _, allow)| allow)
}

fn remember(kind: Kind, allow: bool) {
    let _g = lock(&FILE_LOCK);
    let id = app_id();
    let mut all = read_all();
    all.retain(|(a, k, _)| !(*a == id && k == kind.key()));
    all.push((id, kind.key().to_string(), allow));
    let p = path();
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let text: String = all.iter().map(|(a, k, v)| format!("{a}\t{k}\t{}\n", if *v { "allow" } else { "deny" })).collect();
    let _ = std::fs::write(p, text);
}

/// AVAuthorizationStatus for this app and kind.
pub fn status(kind: Kind) -> i64 {
    match remembered(kind) {
        Some(true) => AUTHORIZED,
        Some(false) => DENIED,
        None => NOT_DETERMINED,
    }
}

/// Ask the user (blocks until they answer) unless they already did; returns whether access is granted.
pub fn request(kind: Kind) -> bool {
    if let Some(a) = remembered(kind) {
        return a;
    }
    if let Some(forced) = std::env::var("OBUNTU_MAC_PRIVACY_ANSWER").ok() {
        // test / policy hook: answer without a prompt
        let allow = forced == "allow";
        remember(kind, allow);
        return allow;
    }
    if std::env::var("OBUNTU_MAC_OFFSCREEN").as_deref() == Ok("1") {
        return false;
    }
    let app = app_id();
    let r = Command::new("obuntu-form")
        .args(["--confirm", &format!("Allow {app} to use {}?", kind.noun()), &format!("{app} wants to use {}. You can change this later in Privacy settings.", kind.noun()), "Allow"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match r {
        Ok(s) if s.code() == Some(0) => {
            remember(kind, true);
            true
        }
        Ok(s) if s.code() == Some(1) => {
            remember(kind, false);
            false
        }
        // no Obuntu shell to ask in (exit 2) or obuntu-form missing: the answer stays "not determined"
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_remembered_per_app_and_kind() {
        let dir = std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".into());
        let f = format!("{dir}/obuntu-privacy-{}", std::process::id());
        std::env::set_var("OBUNTU_MAC_PRIVACY_FILE", &f);
        let _ = std::fs::remove_file(&f);
        assert_eq!(status(Kind::Camera), NOT_DETERMINED);
        std::env::set_var("OBUNTU_MAC_PRIVACY_ANSWER", "allow");
        assert!(request(Kind::Camera));
        assert_eq!(status(Kind::Camera), AUTHORIZED);
        assert_eq!(status(Kind::Microphone), NOT_DETERMINED);
        std::env::set_var("OBUNTU_MAC_PRIVACY_ANSWER", "deny");
        assert!(!request(Kind::Microphone));
        assert_eq!(status(Kind::Microphone), DENIED);
        // an earlier answer is not asked again
        std::env::set_var("OBUNTU_MAC_PRIVACY_ANSWER", "allow");
        assert!(!request(Kind::Microphone));
        std::env::remove_var("OBUNTU_MAC_PRIVACY_ANSWER");
        std::env::remove_var("OBUNTU_MAC_PRIVACY_FILE");
        let _ = std::fs::remove_file(&f);
    }
}
