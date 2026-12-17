//! Is a problem in Obuntu's own code, or in something else? Decided from paths, units and packages.

use regex::Regex;
use std::sync::OnceLock;

use crate::util::{basename, Runner};

pub const OBUNTU_PREFIXES: [&str; 7] = [
    "/usr/local/bin/obuntu-",
    "/usr/local/lib/obuntu/",
    "/usr/share/obuntu/",
    "/etc/obuntu/",
    "/usr/lib/obuntu/",
    "/etc/systemd/user/obuntu-",
    "/etc/systemd/system/obuntu-",
];

fn unit_rx() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^obuntu[-_.@]").unwrap())
}

fn pkg_rx() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^obuntu-[a-z0-9.+-]+$").unwrap())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Classified {
    pub origin: String,
    pub component: String,
    pub path: String,
    pub package: String,
}

#[derive(Default, Clone)]
pub struct Args<'a> {
    pub exe: &'a str,
    pub cmdline: &'a str,
    pub unit: &'a str,
    pub component: &'a str,
    pub fragment: &'a str,
}

/// The deb that owns this file ('' for none: AppImage, Flatpak, a script the user made).
pub fn package_of(path: &str, run: Runner) -> String {
    if path.is_empty() || !path.starts_with('/') {
        return String::new();
    }
    let out = run(&["dpkg", "-S", path]);
    static R: OnceLock<Regex> = OnceLock::new();
    let re = R.get_or_init(|| Regex::new(r"^([a-z0-9][a-z0-9.+-]*)(?::[a-z0-9]+)?: ").unwrap());
    re.captures(out.trim()).map(|m| m[1].to_string()).unwrap_or_default()
}

pub fn obuntu_path(p: &str) -> bool {
    OBUNTU_PREFIXES.iter().any(|x| p.starts_with(x))
}

/// Thread names Chromium/Electron give their threads (the kernel keeps 15 characters). A crash in one of
/// these is reported as the thread's name ("CrBrowserMain"), which says nothing about the program.
pub fn is_generic_thread_name(comm: &str) -> bool {
    const EXACT: [&str; 10] = [
        "CrBrowserMain", "CrGpuMain", "CrRendererMain", "CrUtilityMain", "CrNetworkServi", "CrNetworkService", "NetworkService", "GpuWatchdog",
        "AudioThread", "MemoryInfra",
    ];
    const PREFIX: [&str; 11] = [
        "ThreadPool", "Chrome_", "VizCompositor", "CompositorTile", "DedicatedWorker", "ServiceWorker", "CanvasRaster", "Compositor",
        "BrokerProcess", "ThreadPoolForeg", "gpu-process",
    ];
    EXACT.contains(&comm) || PREFIX.iter().any(|p| comm.starts_with(p))
}

/// True when the crashing process is `timeout` (GNU or rust-coreutils / uutils), which re-raises a child's
/// fatal signal and dumps core as a pass-through wrapper rather than crashing on its own.
pub fn is_timeout_wrapper(comm: &str, exe: &str, cmdline: &str) -> bool {
    let c = comm.trim().to_ascii_lowercase();
    if matches!(c.as_str(), "timeout" | "uu_timeout" | "gnu-timeout") {
        return true;
    }
    let b = basename(exe.trim()).to_ascii_lowercase();
    if matches!(b.as_str(), "timeout" | "uu_timeout" | "gnu-timeout") {
        return true;
    }
    if exe.ends_with("/coreutils/timeout") || exe == "/usr/bin/timeout" || exe == "/bin/timeout" {
        return true;
    }
    if b == "coreutils" || c == "coreutils" {
        let mut toks = cmdline.split_whitespace();
        if let Some(a0) = toks.next() {
            if basename(a0).eq_ignore_ascii_case("timeout") {
                return true;
            }
            if let Some(a1) = toks.next() {
                if a1 == "timeout" || a1 == "--coreutils-prog=timeout" {
                    return true;
                }
            }
        }
    }
    false
}

/// True for test-harness coredumps (`timeout` signal pass-through, `cargo test` binaries under
/// `target*/...deps/`, or `--test-threads` runners) that should stay quiet (no popup, no push hooks).
pub fn is_test_harness_noise(comm: &str, exe: &str, cmdline: &str) -> bool {
    if is_timeout_wrapper(comm, exe, cmdline) {
        return true;
    }
    static CARGO_TEST_EXE: OnceLock<Regex> = OnceLock::new();
    let cargo_exe = CARGO_TEST_EXE.get_or_init(|| Regex::new(r"/target[^/]*/(?:[^/]+/){1,2}deps/").unwrap());
    if cargo_exe.is_match(exe) {
        return true;
    }
    if cmdline.contains("--test-threads") {
        return true;
    }
    false
}

/// True for transient agent scopes (e.g. `t3code-*.scope`) whose unit failures are ephemeral command
/// timeouts/exits rather than persistent system or desktop service outages.
pub fn is_transient_agent_scope(unit: &str) -> bool {
    let u = unit.trim().to_ascii_lowercase();
    u.starts_with("t3code-") && u.ends_with(".scope") && u.len() > "t3code-.scope".len()
}

/// {origin: 'obuntu'|'third-party', component, path, package}. Obuntu = anything that runs from Obuntu's own
/// folders (also a Python/shell script run by python3/bash), an obuntu-* unit or package.
pub fn classify(a: &Args, run: Runner) -> Classified {
    let args: Vec<&str> = a.cmdline.split_whitespace().collect();
    let mut comp = basename(if a.component.is_empty() { "" } else { a.component }).trim().to_string();
    // A generic Chromium/Electron thread name ("CrBrowserMain") is not the program: name it from the executable.
    if !a.exe.is_empty() && is_generic_thread_name(&comp) {
        comp = basename(a.exe);
    }
    let mut cand: Vec<&str> = vec![a.exe];
    // Do not attribute a `timeout` wrapper's own signal-passthrough coredump to an Obuntu path in its cmdline.
    if !is_timeout_wrapper(&comp, a.exe, a.cmdline) {
        cand.extend(args.iter().take(6));
    }
    cand.push(a.fragment);
    let own = cand.iter().find(|c| !c.is_empty() && obuntu_path(c)).copied().unwrap_or("");
    let unit_name = a.unit.trim();
    let mut pkg = String::new();
    if own.is_empty() && !a.exe.is_empty() && !a.exe.starts_with("/tmp/") {
        pkg = package_of(a.exe, run);
    }
    let (origin, path);
    if !own.is_empty() {
        origin = "obuntu";
        path = own.to_string();
        let p = package_of(own, run);
        pkg = if p.is_empty() { "obuntu-core".to_string() } else { p };
    } else if unit_rx().is_match(unit_name) || unit_rx().is_match(&comp) {
        origin = "obuntu";
        path = if a.fragment.is_empty() { a.exe.to_string() } else { a.fragment.to_string() };
    } else if pkg_rx().is_match(&pkg) {
        origin = "obuntu";
        path = a.exe.to_string();
    } else {
        origin = "third-party";
        path = if a.exe.is_empty() { a.fragment.to_string() } else { a.exe.to_string() };
    }
    let name = if !comp.is_empty() {
        comp
    } else if !own.is_empty() && !basename(own).is_empty() {
        basename(own)
    } else if !unit_name.is_empty() {
        unit_name.to_string()
    } else {
        basename(a.exe)
    };
    Classified { origin: origin.into(), component: name, path, package: pkg }
}

/// Where a file lives in the obuntu-os/obuntu repository ('' when it is not one of ours):
/// /usr/local/bin/x -> overlay/usr/local/bin/x.
#[cfg_attr(not(test), allow(dead_code))]
pub fn repo_path(path: &str) -> String {
    for pre in OBUNTU_PREFIXES {
        if path.starts_with(pre) {
            return format!("overlay{path}");
        }
    }
    String::new()
}

#[allow(dead_code)]
impl Classified {
    pub fn to_value(&self) -> serde_json::Value {
        serde_json::json!({"origin": self.origin, "component": self.component, "path": self.path, "package": self.package})
    }
}
