//! Events in, problems out: turn a journal entry / error notification / failed task into one redacted problem
//! record, group repeats, and decide whether to show the ONE calm notification.

use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::OnceLock;

use crate::classify::{self, Args};
use crate::redact::{cap, redact};
use crate::store::{fingerprint, Store};
use crate::util::{self, basename, gs, head, Runner};

pub const MSG_COREDUMP: &str = "fc2e22bc6ee647b6b90729ab34a250b1";
pub const MSG_UNIT_FAILURE: &str = "d9b373ed55a64feb8242e02dbe79a49c";
pub const IGNORED_SIGNALS: [&str; 4] = ["SIGQUIT", "SIGTERM", "SIGINT", "SIGHUP"];
pub const NOTIFY_WINDOW: f64 = 600.0;
pub const FOLD_SECONDS: f64 = 120.0;
pub const NOTIFY_MAX: usize = 2; // at most this many pop-ups per 10 minutes, then one summary

/// `journalctl` match arguments: coredumps OR unit failures.
pub fn journal_match() -> Vec<String> {
    vec![format!("MESSAGE_ID={MSG_COREDUMP}"), "+".into(), format!("MESSAGE_ID={MSG_UNIT_FAILURE}")]
}

fn ignored_units() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^(systemd-coredump@|user-runtime-dir@|user@\d+|session-|getty@|app-.*\.scope|run-)").unwrap())
}

/// What the collector needs from the system: a way to run programs, whether systemd-coredump is installed and
/// who we are. Faked in the tests.
pub struct Env<'a> {
    pub run: Runner<'a>,
    pub coredump: bool,
    pub uid: u32,
}

impl Env<'static> {
    pub fn system() -> Env<'static> {
        Env { run: &util::sys_run, coredump: coredump_available(), uid: unsafe { libc::getuid() } }
    }
}

/// True when systemd-coredump is installed, i.e. a real MSG_COREDUMP entry will follow a crashed unit.
pub fn coredump_available() -> bool {
    ["/usr/lib/systemd/systemd-coredump", "/lib/systemd/systemd-coredump"].iter().any(|p| std::path::Path::new(p).exists())
}

pub fn friendly(name: &str) -> String {
    let n = name.strip_suffix(".service").unwrap_or(name);
    if n.is_empty() { "a program".into() } else { n.into() }
}

#[derive(Default)]
pub struct Ev<'a> {
    pub source: &'a str,
    pub unit: &'a str,
    pub exe: &'a str,
    pub cmdline: &'a str,
    pub component: &'a str,
    pub fragment: &'a str,
    pub extra_fp: &'a str,
    pub evidence: Vec<(&'a str, String)>,
    /// Skip the desktop pop-up (e.g. panel tasks and error notifications the user already sees).
    pub quiet: bool,
    /// Also skip push webhooks / local hook commands (for noisy test-harness coredumps and transient agent scopes).
    pub no_hooks: bool,
}

pub fn make_event(kind: &str, subject: &str, title: &str, o: &Ev, run: Runner) -> Value {
    let comp = if o.component.is_empty() { subject } else { o.component };
    let org = classify::classify(&Args { exe: o.exe, cmdline: o.cmdline, unit: o.unit, component: comp, fragment: o.fragment }, run);
    // e.g. the path of a unit file in the home folder
    let org = json!({"origin": redact(&org.origin), "component": redact(&org.component), "path": redact(&org.path), "package": redact(&org.package)});
    let mut evidence = Map::new();
    for (k, v) in &o.evidence {
        if !v.is_empty() {
            evidence.insert(k.to_string(), json!(redact(v)));
        }
    }
    json!({"fp": fingerprint(kind, subject, o.extra_fp), "kind": kind, "subject": subject, "unit": o.unit,
           "title": head(&redact(title), 120), "origin": org, "source": o.source, "evidence": evidence,
           "quiet": o.quiet, "no_hooks": o.no_hooks})
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

fn is_multi_app_runtime(comm: &str) -> bool {
    let low = comm.to_ascii_lowercase();
    matches!(
        low.as_str(),
        "obuntu-mac"
            | "python"
            | "python3"
            | "node"
            | "nodejs"
            | "electron"
            | "bash"
            | "sh"
            | "zsh"
            | "ruby"
            | "perl"
            | "php"
            | "wine"
            | "wine64"
            | "java"
            | "dotnet"
    ) || low.starts_with("python3.")
}

/// Extract the target `.app` bundle (for macOS/obuntu-mac runtimes) or script/module name (for multi-app runtimes)
/// from `COREDUMP_CMDLINE`, so crashes in different hosted apps don't collapse into one problem ID.
pub fn cmdline_target(comm: &str, cmdline: &str) -> Option<String> {
    let cmd = cmdline.trim();
    if cmd.is_empty() {
        return None;
    }
    // 1. Prefer the innermost `.app` bundle path segment (handles helper apps like `Microsoft Teams WebView.app`
    //    nested inside `Microsoft Teams.app`, including bundle names with spaces).
    static APP_PATH: OnceLock<Regex> = OnceLock::new();
    let app_path = APP_PATH.get_or_init(|| Regex::new(r"(?i)/([^/\x00\x27\x22]+\.app)(?:[/\s\x27\x22\x00]|$)").unwrap());
    if let Some(m) = app_path.captures_iter(cmd).last() {
        let name = m[1].trim();
        if !name.is_empty() {
            return Some(head(name, 48));
        }
    }
    static APP_BARE: OnceLock<Regex> = OnceLock::new();
    let app_bare = APP_BARE.get_or_init(|| Regex::new(r"(?i)(?:^|\s)([^\s/\x00\x27\x22]+\.app)(?:[/\s\x27\x22\x00]|$)").unwrap());
    if let Some(m) = app_bare.captures_iter(cmd).last() {
        let name = m[1].trim();
        if !name.is_empty() {
            return Some(head(name, 48));
        }
    }
    if !is_multi_app_runtime(comm) {
        return None;
    }
    // 2. For script/runtime hosts (`python3`, `node`, `electron`, `obuntu-mac`, etc.), pick the first target
    //    module (`-m mod`) or positional script/binary basename.
    let mut it = cmd.split_whitespace();
    let _argv0 = it.next()?;
    let mut take_module = false;
    let is_mac_host = comm.eq_ignore_ascii_case("obuntu-mac");
    for tok in it {
        let tok = tok.trim_matches(|c| c == '\'' || c == '"');
        if tok.is_empty() {
            continue;
        }
        if take_module {
            return Some(head(tok, 48));
        }
        if tok == "-m" || tok == "--module" {
            take_module = true;
            continue;
        }
        if tok.starts_with('-') {
            continue;
        }
        if is_mac_host && matches!(tok, "run" | "open" | "launch" | "exec") {
            continue;
        }
        let base = basename(tok);
        if !base.is_empty() && !base.eq_ignore_ascii_case(comm) {
            return Some(head(&base, 48));
        }
    }
    None
}

fn is_noise_module(module: &str) -> bool {
    let m = basename(module.trim()).to_ascii_lowercase();
    m.is_empty()
        || m == "n/a"
        || m == "linux-vdso.so.1"
        || m.starts_with("libc.so")
        || m.starts_with("libpthread.so")
        || m.starts_with("libm.so")
        || m.starts_with("libdl.so")
        || m.starts_with("librt.so")
        || m.starts_with("ld-linux")
        || m.starts_with("libgcc_s.so")
        || m.starts_with("libstdc++.so")
        || m.starts_with("libasan.so")
}

fn is_noise_symbol(sym: &str) -> bool {
    let s = sym.trim();
    if s.is_empty() || s == "n/a" || s == "?" {
        return true;
    }
    let low = s.to_ascii_lowercase();
    matches!(
        low.as_str(),
        "abort"
            | "raise"
            | "kill"
            | "gsignal"
            | "tgkill"
            | "pthread_kill"
            | "__pthread_kill_implementation"
            | "__gi_raise"
            | "__gi_abort"
            | "__assert_fail"
            | "__assert_fail_base"
            | "__stack_chk_fail"
            | "rust_begin_unwind"
            | "rust_panic"
            | "__cxa_throw"
            | "__cxa_rethrow"
            | "_unwind_raiseexception"
            | "std::terminate"
            | "_zst9terminatev"
    ) || low.contains("rust_begin_unwind")
        || low.contains("panic_fmt")
        || low.contains("begin_panic")
}

/// Parse the first meaningful (non-libc, non-`n/a`, non-abort-trampoline) frame symbol from the crashing
/// thread's `systemd-coredump` stack trace in `MESSAGE`.
pub fn crash_symbol(message: &str) -> Option<String> {
    static FRAME: OnceLock<Regex> = OnceLock::new();
    let frame = FRAME.get_or_init(|| Regex::new(r"^\s*#\d+\s+0x[0-9a-fA-F]+\s+(.+?)\s+\(([^()]+)\)\s*$").unwrap());
    let mut seen_trace = false;
    for raw in message.lines() {
        let line = raw.trim();
        if line.starts_with("Stack trace of thread ") {
            if seen_trace {
                break; // only inspect the crashing (first) thread
            }
            seen_trace = true;
            continue;
        }
        let Some(c) = frame.captures(line) else { continue };
        let sym = c[1].trim();
        let mod_field = c[2].split(" + ").next().unwrap_or("").trim();
        if is_noise_symbol(sym) || is_noise_module(mod_field) {
            continue;
        }
        return Some(head(sym, 56));
    }
    None
}

/// Build the coredump fingerprint discriminator: `SIG[|target][|symbol]`.
/// When neither target nor symbol is present, this equals `sig` (preserving legacy fingerprints).
pub fn coredump_extra_fp(sig: &str, comm: &str, cmdline: &str, message: &str) -> (String, Option<String>, Option<String>) {
    let target = cmdline_target(comm, cmdline);
    let symbol = crash_symbol(message);
    let mut parts: Vec<&str> = Vec::with_capacity(3);
    if !sig.is_empty() {
        parts.push(sig);
    }
    if let Some(ref t) = target {
        parts.push(t.as_str());
    }
    if let Some(ref s) = symbol {
        parts.push(s.as_str());
    }
    (parts.join("|"), target, symbol)
}

/// True for test-harness coredumps (`timeout` re-raising a child's fatal signal, `cargo test` binaries under
/// `target*/.../deps/`, or `--test-threads` runners) that should stay quiet (no popup, no push webhook).
pub fn is_test_harness_crash(comm: &str, exe: &str, cmdline: &str) -> bool {
    classify::is_test_harness_noise(comm, exe, cmdline)
}

/// One `journalctl -o json` line -> an event, or None when it is not a problem worth keeping.
pub fn event_from_journal(e: &HashMap<String, String>, env: &Env) -> Option<Value> {
    let get = |k: &str| e.get(k).map(|s| s.as_str()).unwrap_or("");
    let uid = env.uid;
    let mid = get("MESSAGE_ID");
    if mid == MSG_COREDUMP {
        let sig = get("COREDUMP_SIGNAL_NAME");
        let cuid = e.get("COREDUMP_UID").or_else(|| e.get("_UID")).map(|s| s.as_str()).unwrap_or("");
        if IGNORED_SIGNALS.contains(&sig) || !is_digits(cuid) {
            return None;
        }
        let cuid_n: u64 = cuid.parse().unwrap_or(u64::MAX);
        if cuid_n != uid as u64 && cuid_n >= 1000 {
            return None;
        }
        let exe = get("COREDUMP_EXE");
        let raw_comm = if get("COREDUMP_COMM").is_empty() { basename(exe) } else { get("COREDUMP_COMM").to_string() };
        // Chromium/Electron crash in a thread named "CrBrowserMain": name the program from its executable instead.
        let generic = !exe.is_empty() && classify::is_generic_thread_name(&raw_comm);
        let comm = if generic { basename(exe) } else { raw_comm.clone() };
        let cmdline = get("COREDUMP_CMDLINE");
        // `timeout` re-raises its child's fatal signal on itself: the program that really crashed has its own
        // coredump entry just before this one, so the wrapper's copy is only a duplicate with a meaningless name.
        if classify::is_timeout_wrapper(&comm, exe, cmdline) {
            return None;
        }
        let message = get("MESSAGE");
        let (extra_fp, target, symbol) = coredump_extra_fp(sig, &comm, cmdline, message);
        let test_harness = is_test_harness_crash(&comm, exe, cmdline);
        let unit = if get("COREDUMP_USER_UNIT").is_empty() { get("COREDUMP_UNIT") } else { get("COREDUMP_USER_UNIT") };
        let mut evidence = vec![("program", comm.clone())];
        if generic {
            evidence.push(("thread", raw_comm.clone()));
        }
        if let Some(t) = target {
            evidence.push(("target", t));
        }
        if let Some(s) = symbol {
            evidence.push(("symbol", s));
        }
        if test_harness {
            evidence.push(("test harness", "yes".to_string()));
        }
        evidence.extend([
            ("executable", exe.to_string()),
            ("signal", sig.to_string()),
            ("pid", get("COREDUMP_PID").to_string()),
            ("command line", cmdline.to_string()),
            ("unit", unit.to_string()),
            ("message", message.to_string()),
            ("time", get("__REALTIME_TIMESTAMP").to_string()),
        ]);
        return Some(make_event(
            "crash",
            &comm,
            &format!("{comm} stopped unexpectedly"),
            &Ev { source: "coredump", unit, exe, cmdline, extra_fp: &extra_fp, evidence, quiet: test_harness, no_hooks: test_harness, ..Default::default() },
            env.run,
        ));
    }
    if mid == MSG_UNIT_FAILURE {
        let user_unit = get("USER_UNIT");
        let unit = if user_unit.is_empty() { get("UNIT") } else { user_unit };
        if unit.is_empty() || ignored_units().is_match(unit) {
            return None;
        }
        if !user_unit.is_empty() && e.get("_UID").map(|s| s.clone()).unwrap_or_else(|| uid.to_string()) != uid.to_string() {
            return None; // another user's service
        }
        let result = get("UNIT_RESULT");
        let scope = if user_unit.is_empty() { "system" } else { "user" };
        let transient_scope = classify::is_transient_agent_scope(unit);
        if (result == "core-dump" || result == "signal") && !env.coredump {
            // No systemd-coredump on this system, so no coredump entry will ever arrive: the unit failure is the
            // only evidence of the crash. Record it as the crash it is (same shape as a coredump event).
            let prog = friendly(unit);
            let log = unit_log(unit, scope, env.run, 25);
            static R: OnceLock<Regex> = OnceLock::new();
            let m = R.get_or_init(|| Regex::new(r"status=\d+/([A-Z0-9]+)").unwrap()).captures(&log).map(|c| format!("SIG{}", &c[1])).unwrap_or_default();
            let fp = if m.is_empty() { result.to_string() } else { m.clone() };
            let mut evidence = vec![
                ("program", prog.clone()),
                ("signal", m.clone()),
                ("unit", unit.to_string()),
                ("scope", scope.to_string()),
                ("result", result.to_string()),
                ("message", get("MESSAGE").to_string()),
                ("log", cap(&log, 25, 2400)),
            ];
            if transient_scope {
                evidence.push(("transient scope", "yes".to_string()));
            }
            return Some(make_event(
                "crash",
                &prog,
                &format!("{prog} stopped unexpectedly"),
                &Ev {
                    source: "journal",
                    unit,
                    component: unit,
                    extra_fp: &fp,
                    evidence,
                    quiet: transient_scope,
                    no_hooks: transient_scope,
                    ..Default::default()
                },
                env.run,
            ));
        }
        let mut argv = vec!["systemctl"];
        if !user_unit.is_empty() {
            argv.push("--user");
        }
        argv.extend(["show", "-p", "FragmentPath", "--value", unit]);
        let frag = (env.run)(&argv).trim().to_string();
        let raw_log = unit_log(unit, scope, env.run, 25);
        if scope == "user" && result == "exit-code" && lost_the_display(&raw_log) {
            return None; // the desktop session ended under it (sign-out, restart): not a problem
        }
        let log = cap(&raw_log, 25, 2400);
        let mut evidence = vec![
            ("unit", unit.to_string()),
            ("scope", scope.to_string()),
            ("result", result.to_string()),
            ("message", get("MESSAGE").to_string()),
            ("unit file", frag.clone()),
            ("log", log),
        ];
        if transient_scope {
            evidence.push(("transient scope", "yes".to_string()));
        }
        return Some(make_event(
            "unit",
            unit,
            &format!("{} failed", friendly(unit)),
            &Ev {
                source: "journal",
                unit,
                fragment: &frag,
                component: unit,
                extra_fp: result,
                evidence,
                quiet: transient_scope,
                no_hooks: transient_scope,
                ..Default::default()
            },
            env.run,
        ));
    }
    None
}

/// True when a desktop app/service's last words say the display went away: the compositor ended (sign-out,
/// restart) before the service was stopped, so it exited with an error that is not a fault of its own.
/// Only the last few lines count, so an old disconnect cannot hide a new failure.
pub fn lost_the_display(log: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = R.get_or_init(|| {
        Regex::new(r"(?i)(Error reading events from display: Broken pipe|Lost connection to Wayland compositor|Error \d+ \(Broken pipe\) dispatching to Wayland display|The Wayland connection broke)")
            .unwrap()
    });
    let lines: Vec<&str> = log.lines().collect();
    lines[lines.len().saturating_sub(4)..].iter().any(|l| r.is_match(l))
}

pub fn unit_log(unit: &str, scope: &str, run: Runner, lines: usize) -> String {
    static R: OnceLock<Regex> = OnceLock::new();
    let ok = R.get_or_init(|| Regex::new(r"^[A-Za-z0-9@_.:\\-]{1,120}$").unwrap()).is_match(unit);
    if !ok {
        return String::new();
    }
    let n = lines.to_string();
    let mut argv = vec!["journalctl"];
    if scope == "user" {
        argv.push("--user");
    }
    argv.extend(["-u", unit, "-n", &n, "--no-pager", "-o", "short"]);
    run(&argv)
}

pub fn event_from_notification(title: &str, body: &str, component: &str, run: Runner) -> Value {
    let comp = match basename(component).as_str() {
        "" => "obuntu".to_string(),
        c => c.to_string(),
    };
    let t = title.trim();
    let mut ev = make_event(
        "error",
        &comp,
        if t.is_empty() { "An error" } else { t },
        &Ev {
            source: "notification",
            component: &comp,
            extra_fp: title,
            quiet: true,
            evidence: vec![("message", format!("{title}\n{body}").trim().to_string()), ("program", comp.clone())],
            ..Default::default()
        },
        run,
    );
    // an error that came from an obuntu_notify call is Obuntu's own unless it names another program
    if gs(&ev["origin"], "path").is_empty() && comp.starts_with("obuntu") {
        ev["origin"]["origin"] = json!("obuntu");
    }
    ev
}

pub fn event_from_task(title: &str, log: &str, code: Option<i64>, run: Runner) -> Value {
    let mut ev = make_event(
        "task",
        title,
        &format!("{title} failed"),
        &Ev {
            source: "task",
            component: "obuntu",
            extra_fp: title,
            quiet: true,
            evidence: vec![("task", title.to_string()), ("exit code", code.map(|c| c.to_string()).unwrap_or_default()), ("log", cap(log, 40, 3000))],
            ..Default::default()
        },
        run,
    );
    ev["origin"]["origin"] = json!("obuntu"); // panel tasks are Obuntu's own actions
    ev
}

/// ONE calm pop-up per new problem, with Diagnose. Never more than NOTIFY_MAX per 10 minutes: the rest are folded
/// into a single "N more problems" one.
pub struct Notifier<'a> {
    pub store: &'a Store,
    spawn: Box<dyn Fn(Vec<String>) + 'a>,
}

impl<'a> Notifier<'a> {
    pub fn new(store: &'a Store, spawn: Box<dyn Fn(Vec<String>) + 'a>) -> Notifier<'a> {
        Notifier { store, spawn }
    }

    pub fn system(store: &'a Store) -> Notifier<'a> {
        Notifier::new(
            store,
            Box::new(|argv: Vec<String>| {
                let _ = util::spawn_detached(&argv, &[]);
            }),
        )
    }

    pub fn notify(&self, p: &Value, now: Option<f64>) -> bool {
        let now = now.unwrap_or_else(util::now);
        let recent: Vec<f64> = self.store.meta("notified").and_then(|v| v.as_array().cloned()).unwrap_or_default().iter().filter_map(|t| t.as_f64()).filter(|t| now - t < NOTIFY_WINDOW).collect();
        if recent.len() >= NOTIFY_MAX {
            let held = self.store.meta("held").and_then(|v| v.as_i64()).unwrap_or(0) + 1;
            self.store.set_meta("held", json!(held));
            if held == 1 || held % 5 == 0 {
                let title = if held == 1 { "1 more problem found".to_string() } else { format!("{held} more problems found") };
                self.popup(&title, "Open Problems to see them.", "");
                let mut r = recent.clone();
                r.push(now);
                self.store.set_meta("notified", json!(r));
            }
            return false;
        }
        let mut r = recent;
        r.push(now);
        self.store.set_meta("notified", json!(r));
        self.store.set_meta("held", json!(0));
        let why = match gs(p, "kind") {
            "crash" => "It crashed.",
            "unit" => "A background service stopped working.",
            _ => "",
        };
        self.popup(gs(p, "title"), format!("{why} Obuntu Doctor can look into it. Nothing changes until you approve.").trim(), gs(p, "id"));
        true
    }

    fn popup(&self, title: &str, body: &str, pid: &str) {
        let script = "act=\"$(timeout 900 notify-send -a \"Obuntu Doctor\" -u normal -t 15000 -A default=Diagnose \"$1\" \"$2\" 2>/dev/null)\" || exit 0; \
                      [[ \"$act\" == default ]] && exec obuntu-doctor open \"$3\"; exit 0";
        (self.spawn)(vec!["bash".into(), "-c".into(), script.into(), "_".into(), title.into(), body.into(), pid.into()]);
    }
}

/// How an ingested problem reaches the push hooks (real delivery in the service, a recorder in tests).
pub type Dispatch<'a> = &'a dyn Fn(&Value, bool);

/// Record an event; show the notification only for a NEW problem (never a repeat).
pub fn ingest(ev: Option<Value>, store: &Store, notifier: Option<&Notifier>, dispatch: Dispatch) -> Option<Value> {
    let ev = ev?;
    if !store.config().enabled {
        return None;
    }
    // A service that crashed is ONE problem, not two: the coredump and the unit's "Failed with result 'core-dump'"
    // (either may arrive first) are folded together.
    let now = util::now();
    let unit = gs(&ev, "unit").to_string();
    let kind = gs(&ev, "kind").to_string();
    if !unit.is_empty() && kind == "crash" {
        store.set_meta(&format!("crash:{unit}"), json!(now));
        if let Some(seen) = store.meta(&format!("unitfail:{unit}")).and_then(|v| v.as_array().cloned()) {
            let (t, fp) = (seen.first().and_then(|v| v.as_f64()).unwrap_or(0.0), seen.get(1).and_then(|v| v.as_str()).unwrap_or(""));
            if now - t < FOLD_SECONDS {
                if let Some(old) = store.get(fp) {
                    if util::gi(&old, "count") == 1 && gs(&old, "status") == "new" {
                        store.forget(Some(gs(&old, "id")));
                    }
                }
            }
        }
    } else if !unit.is_empty() && kind == "unit" && matches!(gs(&ev["evidence"], "result"), "core-dump" | "signal") {
        if let Some(t) = store.meta(&format!("crash:{unit}")).and_then(|v| v.as_f64()) {
            if now - t < FOLD_SECONDS {
                return None;
            }
        }
        store.set_meta(&format!("unitfail:{unit}"), json!([now, gs(&ev, "fp")]));
    }
    let (p, is_new) = store.record(&ev, None);
    let quiet = ev.get("quiet").map(util::truthy).unwrap_or(false);
    let no_hooks = ev.get("no_hooks").map(util::truthy).unwrap_or(false);
    if is_new && store.config().notify && !quiet {
        if let Some(n) = notifier {
            n.notify(&p, None);
        }
    }
    if !no_hooks {
        dispatch(&p, is_new);
    }
    Some(p)
}
