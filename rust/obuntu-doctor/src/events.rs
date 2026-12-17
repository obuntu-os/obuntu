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
    pub quiet: bool,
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
           "title": head(&redact(title), 120), "origin": org, "source": o.source, "evidence": evidence, "quiet": o.quiet})
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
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
        let unit = if get("COREDUMP_USER_UNIT").is_empty() { get("COREDUMP_UNIT") } else { get("COREDUMP_USER_UNIT") };
        let mut evidence = vec![("program", comm.clone())];
        if generic {
            evidence.push(("thread", raw_comm.clone()));
        }
        evidence.extend([
            ("executable", exe.to_string()),
            ("signal", sig.to_string()),
            ("pid", get("COREDUMP_PID").to_string()),
            ("command line", get("COREDUMP_CMDLINE").to_string()),
            ("unit", unit.to_string()),
            ("message", get("MESSAGE").to_string()),
            ("time", get("__REALTIME_TIMESTAMP").to_string()),
        ]);
        return Some(make_event(
            "crash",
            &comm,
            &format!("{comm} stopped unexpectedly"),
            &Ev { source: "coredump", unit, exe, cmdline: get("COREDUMP_CMDLINE"), extra_fp: sig, evidence, ..Default::default() },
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
        if (result == "core-dump" || result == "signal") && !env.coredump {
            // No systemd-coredump on this system, so no coredump entry will ever arrive: the unit failure is the
            // only evidence of the crash. Record it as the crash it is (same shape as a coredump event).
            let prog = friendly(unit);
            let log = unit_log(unit, scope, env.run, 25);
            static R: OnceLock<Regex> = OnceLock::new();
            let m = R.get_or_init(|| Regex::new(r"status=\d+/([A-Z0-9]+)").unwrap()).captures(&log).map(|c| format!("SIG{}", &c[1])).unwrap_or_default();
            let fp = if m.is_empty() { result.to_string() } else { m.clone() };
            return Some(make_event(
                "crash",
                &prog,
                &format!("{prog} stopped unexpectedly"),
                &Ev {
                    source: "journal",
                    unit,
                    component: unit,
                    extra_fp: &fp,
                    evidence: vec![
                        ("program", prog.clone()),
                        ("signal", m.clone()),
                        ("unit", unit.to_string()),
                        ("scope", scope.to_string()),
                        ("result", result.to_string()),
                        ("message", get("MESSAGE").to_string()),
                        ("log", cap(&log, 25, 2400)),
                    ],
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
        let log = cap(&unit_log(unit, scope, env.run, 25), 25, 2400);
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
                evidence: vec![
                    ("unit", unit.to_string()),
                    ("scope", scope.to_string()),
                    ("result", result.to_string()),
                    ("message", get("MESSAGE").to_string()),
                    ("unit file", frag.clone()),
                    ("log", log),
                ],
                ..Default::default()
            },
            env.run,
        ));
    }
    None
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
                self.popup(&format!("{held} more problems found"), "Open Problems to see them.", "");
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
    if is_new && store.config().notify && !quiet {
        if let Some(n) = notifier {
            n.notify(&p, None);
        }
    }
    if !quiet {
        dispatch(&p, is_new);
    }
    Some(p)
}
