//! Behaviour tests. Keychain tests talk only to a throwaway keyring on a private bus.

mod codesign;
mod crypto;
mod keychain;
mod keys;
mod ssl;
mod trust;

use crate::cf::{self, CFRef};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Once, OnceLock};

/// Registers Foundation's classes, which errors and Foundation inputs need.
pub fn foundation() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| obuntu_abi_foundation::register_symbols(&mut HashMap::new()));
}

/// A new directory, removed when dropped.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Scratch {
        static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!("obsec-{name}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("scratch directory");
        Scratch(path)
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `openssl` in `directory` and returns what it printed; panics if it fails.
pub fn openssl(directory: &Path, arguments: &[&str]) -> Vec<u8> {
    let out = Command::new("openssl").args(arguments).current_dir(directory).output().expect("openssl is installed");
    assert!(out.status.success(), "openssl {arguments:?}: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

// The shell keeps the bus and keyring alive until the test process closes its input, however
// that process ends, then removes them.
const SUPERVISOR: &str = r#"
dbus-daemon --session --nofork --nopidfile --address="unix:path=$1/bus" 2>/dev/null & bus=$!
trap 'kill $bus $keyring 2>/dev/null; rm -rf "$1"' EXIT
for i in $(seq 200); do [ -S "$1/bus" ] && break; sleep 0.05; done
export DBUS_SESSION_BUS_ADDRESS="unix:path=$1/bus"
printf test | gnome-keyring-daemon --foreground --components=secrets --unlock >/dev/null 2>&1 & keyring=$!
for i in $(seq 400); do
  dbus-send --session --print-reply --dest=org.freedesktop.DBus /org/freedesktop/DBus \
    org.freedesktop.DBus.NameHasOwner string:org.freedesktop.secrets 2>/dev/null | grep -q 'boolean true' && break
  sleep 0.05
done
echo ready
cat >/dev/null
"#;

/// Starts the private keyring (once) and points this process at it. Every test that can
/// reach the keychain calls this first; `secret` refuses to connect otherwise.
pub fn keyring() {
    static KEYRING: OnceLock<std::sync::Mutex<Child>> = OnceLock::new();
    foundation();
    KEYRING.get_or_init(|| {
        // Kept short: a socket path has at most 107 bytes.
        let root = PathBuf::from(format!("/tmp/obsec-bus-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for name in ["home", "data", "run"] {
            std::fs::create_dir_all(root.join(name)).expect("keyring directory");
        }
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root.join("run"), std::fs::Permissions::from_mode(0o700)).expect("permissions");
        let environment = [("HOME", root.join("home")), ("XDG_DATA_HOME", root.join("data")), ("XDG_RUNTIME_DIR", root.join("run"))];
        let mut child = Command::new("/bin/sh")
            .args(["-c", SUPERVISOR, "keyring"])
            .arg(&root)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .envs(environment.clone())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("private keyring");
        let mut line = String::new();
        BufReader::new(child.stdout.take().expect("piped")).read_line(&mut line).expect("keyring ready");
        assert_eq!(line.trim(), "ready", "the private keyring did not start");
        for (name, value) in environment {
            std::env::set_var(name, value);
        }
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}/bus", root.display()));
        std::env::remove_var("GNOME_KEYRING_CONTROL");
        crate::secret::TEST_BUS_READY.store(true, std::sync::atomic::Ordering::SeqCst);
        std::sync::Mutex::new(child)
    });
}

/// A dictionary from `(key, value)` pairs, giving up the values' references.
pub fn dictionary(entries: &[(&str, CFRef)]) -> CFRef {
    let d = cf::Dict::new();
    for &(k, v) in entries {
        d.put(k, v);
    }
    d.0
}

pub fn text(value: CFRef) -> String {
    cf::read_string(value).expect("a string")
}

pub fn blob(value: CFRef) -> Vec<u8> {
    cf::read_data(value).expect("data")
}
