//! The redacted context pack for one problem: what the rules look at and what a local AI (or a developer) reads.
//! Every section is redacted and size-capped; nothing here is sent anywhere.

use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

use crate::events::unit_log;
use crate::redact::{cap, redact};
use crate::util::{self, clen, gs, tail, truthy, Runner};

pub const CAP_TOTAL: usize = 9000;
pub const APT_HISTORY: &str = "/var/log/apt/history.log";
pub const RELEASE: &str = "/etc/obuntu/release";
pub const RECENT_DAYS: f64 = 3.0;

#[derive(Clone, Debug)]
pub struct Section {
    pub name: String,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct Upgraded {
    pub pkg: String,
    pub old: String,
    pub new: String,
}

#[derive(Clone, Debug)]
pub struct Change {
    pub ts: f64,
    pub date: String,
    pub command: String,
    pub upgraded: Vec<Upgraded>,
    pub installed: Vec<String>,
    #[allow(dead_code)]
    pub removed: Vec<String>,
}

/// What the fix rules look at.
#[derive(Clone, Debug, Default)]
#[allow(dead_code)] // kind/origin/subject/signal/executable: kept for the rules and for debugging
pub struct Facts {
    pub kind: String,
    pub unit: String,
    pub scope: String,
    pub origin: String,
    pub package: String,
    pub subject: String,
    pub signal: String,
    pub executable: String,
    /// None when the problem has no (clean) unit name; Some(empty) when systemctl said nothing.
    pub unit_state: Option<Map<String, Value>>,
    pub log_text: String,
    pub recent_changes: Vec<Change>,
    pub versions: Map<String, Value>,
}

#[derive(Clone, Debug, Default)]
pub struct Context {
    pub sections: Vec<Section>,
    pub facts: Facts,
}

impl Context {
    pub fn sections_json(&self) -> Value {
        Value::Array(self.sections.iter().map(|s| json!({"name": s.name, "text": s.text})).collect())
    }
}

fn kv(text: &str) -> Map<String, Value> {
    let mut out = Map::new();
    for ln in text.lines() {
        if let Some((k, v)) = ln.split_once('=') {
            out.insert(k.trim().to_string(), json!(v.trim()));
        }
    }
    out
}

/// The signal and the top frames of the crashing thread, from coredumpctl ('' when not kept).
pub fn backtrace(pid: &str, run: Runner) -> String {
    if pid.is_empty() || pid.len() > 9 || !pid.chars().all(|c| c.is_ascii_digit()) {
        return String::new();
    }
    let txt = run(&["coredumpctl", "info", pid, "--no-pager"]);
    static R: OnceLock<Regex> = OnceLock::new();
    let frame = R.get_or_init(|| Regex::new(r"^#\d+").unwrap());
    let (mut keep, mut frames, mut in_trace): (Vec<String>, usize, bool) = (vec![], 0, false);
    for ln in txt.lines() {
        let s = ln.trim();
        if s.starts_with("Signal:") || s.starts_with("Command Line:") || s.starts_with("Executable:") {
            keep.push(s.to_string());
        } else if s.starts_with("Stack trace of thread") {
            if frames > 0 {
                break;
            }
            in_trace = true;
            keep.push(s.to_string());
        } else if in_trace && frame.is_match(s) {
            if frames < 14 {
                keep.push(s.to_string());
            }
            frames += 1;
        }
    }
    keep.join("\n")
}

/// apt runs of the last days.
pub fn recent_changes(history: &Path, now: Option<f64>, days: f64) -> Vec<Change> {
    let now = now.filter(|n| *n != 0.0).unwrap_or_else(util::now);
    let Ok(bytes) = std::fs::read(history) else { return vec![] };
    let text = String::from_utf8_lossy(&bytes).into_owned();
    static DATE: OnceLock<Regex> = OnceLock::new();
    static UP: OnceLock<Regex> = OnceLock::new();
    static INST: OnceLock<Regex> = OnceLock::new();
    let date_rx = DATE.get_or_init(|| Regex::new(r"^(\d{4})-(\d\d)-(\d\d)\s+(\d\d):(\d\d):(\d\d)").unwrap());
    let up_rx = UP.get_or_init(|| Regex::new(r"([A-Za-z0-9.+:-]+) \(([^,()]+), ([^,()]+)\)").unwrap());
    let inst_rx = INST.get_or_init(|| Regex::new(r"([A-Za-z0-9.+-]+)(?::\w+)? \(").unwrap());
    let mut out = vec![];
    for block in text.split("\n\n") {
        let mut f: HashMap<String, String> = HashMap::new();
        for ln in util::splitlines(block.trim()) {
            if let Some((k, v)) = ln.split_once(": ") {
                f.insert(k.to_string(), v.to_string());
            }
        }
        let start = f.get("Start-Date").cloned().unwrap_or_default();
        let Some(m) = date_rx.captures(&start) else { continue };
        let n = |i: usize| m[i].parse::<i32>().unwrap_or(0);
        let ts = util::mktime(n(1), n(2), n(3), n(4), n(5), n(6));
        if now - ts > days * 86400.0 || ts > now + 3600.0 {
            continue;
        }
        let up: Vec<Upgraded> = up_rx
            .captures_iter(f.get("Upgrade").map(|s| s.as_str()).unwrap_or(""))
            .map(|c| Upgraded { pkg: c[1].split(':').next().unwrap_or("").to_string(), old: c[2].to_string(), new: c[3].to_string() })
            .collect();
        let list = |k: &str| -> Vec<String> { inst_rx.captures_iter(f.get(k).map(|s| s.as_str()).unwrap_or("")).map(|c| c[1].to_string()).take(8).collect() };
        out.push(Change { ts, date: start.clone(), command: f.get("Commandline").cloned().unwrap_or_default(), upgraded: up, installed: list("Install"), removed: list("Remove") });
    }
    out
}

pub fn versions(package: &str, run: Runner, release: &Path) -> Map<String, Value> {
    let mut rel: HashMap<String, String> = HashMap::new();
    static R: OnceLock<Regex> = OnceLock::new();
    let rx = R.get_or_init(|| Regex::new(r##"^(\w+)="?([^"#]*)"?"##).unwrap());
    if let Ok(t) = std::fs::read(release) {
        for ln in String::from_utf8_lossy(&t).lines() {
            if let Some(m) = rx.captures(ln) {
                rel.insert(m[1].to_string(), m[2].trim().to_string());
            }
        }
    }
    let mut v = Map::new();
    v.insert("Obuntu".into(), json!(rel.get("OBUNTU_VERSION").cloned().unwrap_or_else(|| "unknown".into())));
    v.insert("Base".into(), json!(rel.get("OBUNTU_BASE_OS").cloned().unwrap_or_else(|| "Ubuntu".into())));
    let k = run(&["uname", "-r"]).trim().to_string();
    v.insert("Kernel".into(), json!(if k.is_empty() { "unknown".to_string() } else { k }));
    static P: OnceLock<Regex> = OnceLock::new();
    if !package.is_empty() && P.get_or_init(|| Regex::new(r"^[a-z0-9][a-z0-9.+-]*$").unwrap()).is_match(package) {
        let pv = run(&["dpkg-query", "-W", "-f=${Version}", package]).trim().to_string();
        if !pv.is_empty() {
            v.insert(format!("Package {package}"), json!(pv));
        }
    }
    v
}

fn unit_ok(unit: &str) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"^[A-Za-z0-9@_.:\\-]{1,120}$").unwrap()).is_match(unit)
}

/// The sections + facts for problem p (facts feed the fix rules).
pub fn build_context(p: &Value, run: Runner, history: &Path, release: &Path, now: Option<f64>) -> Context {
    let empty = json!({});
    let ev = p.get("evidence").filter(|v| v.is_object()).unwrap_or(&empty);
    let org = p.get("origin").filter(|v| v.is_object()).unwrap_or(&empty);
    let unit = if gs(p, "unit").is_empty() { gs(ev, "unit") } else { gs(p, "unit") }.to_string();
    let scope = if gs(ev, "scope").is_empty() { "system" } else { gs(ev, "scope") }.to_string();
    let mut facts = Facts {
        kind: gs(p, "kind").into(),
        unit: unit.clone(),
        scope: scope.clone(),
        origin: gs(org, "origin").into(),
        package: gs(org, "package").into(),
        subject: gs(p, "subject").into(),
        signal: gs(ev, "signal").into(),
        executable: gs(ev, "executable").into(),
        ..Default::default()
    };
    let mut secs: Vec<(String, String)> = vec![];
    let count = p.get("count").map(util::pystr).unwrap_or_else(|| "1".into());
    let comp = if gs(org, "component").is_empty() { gs(p, "subject") } else { gs(org, "component") };
    secs.push((
        "Problem".into(),
        format!(
            "{}\nkind: {}  seen {}x{}\nbelongs to: {} ({}{})",
            gs(p, "title"),
            gs(p, "kind"),
            count,
            if p.get("regressed").map(truthy).unwrap_or(false) { "  (came back after a fix)" } else { "" },
            if gs(org, "origin") == "obuntu" { "Obuntu itself" } else { "another program" },
            comp,
            if gs(org, "package").is_empty() { String::new() } else { format!(", package {}", gs(org, "package")) },
        ),
    ));
    let recorded: Vec<String> = ev.as_object().map(|m| m.iter().filter(|(k, v)| k.as_str() != "log" && truthy(v)).map(|(k, v)| format!("{k}: {}", util::pystr(v))).collect()).unwrap_or_default();
    secs.push(("What was recorded".into(), recorded.join("\n")));
    let bt = if gs(p, "kind") == "crash" { backtrace(gs(ev, "pid"), run) } else { String::new() };
    if !bt.is_empty() {
        secs.push(("Backtrace (top frames)".into(), bt.clone()));
    }
    let mut log = gs(ev, "log").to_string();
    if !unit.is_empty() && unit_ok(&unit) {
        let mut argv = vec!["systemctl"];
        if scope == "user" {
            argv.push("--user");
        }
        argv.extend(["show", &unit, "-p", "ActiveState,SubState,Result,ExecMainStatus,NRestarts,LoadState,UnitFileState"]);
        let st = kv(&run(&argv));
        if !st.is_empty() {
            secs.push(("Service state".into(), st.iter().map(|(k, v)| format!("{k}: {}", util::pystr(v))).collect::<Vec<_>>().join("\n")));
        }
        facts.unit_state = Some(st);
        let l = unit_log(&unit, &scope, run, 25);
        if !l.is_empty() {
            log = l;
        }
    } else if gs(p, "kind") == "crash" && !gs(p, "subject").is_empty() {
        let comm: String = gs(p, "subject").chars().filter(|c| c.is_ascii_alphanumeric() || "._+-".contains(*c)).take(60).collect();
        if !comm.is_empty() {
            let l = run(&["journalctl", "-t", &comm, "-n", "25", "--no-pager", "-o", "short", "--since", "30 min ago"]);
            if !l.is_empty() {
                log = l;
            }
        }
    }
    if !log.is_empty() {
        secs.push(("Recent log".into(), cap(&log, 30, 2600)));
    }
    facts.log_text = format!("{}\n{}\n{}", log, bt, gs(ev, "message")).to_lowercase();
    let ch = recent_changes(history, now, RECENT_DAYS);
    if !ch.is_empty() {
        let lines: Vec<String> = ch[ch.len().saturating_sub(5)..]
            .iter()
            .map(|c| {
                let mut s = format!("{}: {}", c.date, util::head(&c.command, 70));
                if !c.upgraded.is_empty() {
                    s += &format!("; upgraded {}", c.upgraded.iter().take(6).map(|u| u.pkg.as_str()).collect::<Vec<_>>().join(", "));
                }
                if !c.installed.is_empty() {
                    s += &format!("; installed {}", c.installed.iter().take(5).map(|s| s.as_str()).collect::<Vec<_>>().join(", "));
                }
                s
            })
            .collect();
        secs.push((format!("Recent changes (last {} days)", RECENT_DAYS as i64), lines.join("\n")));
    }
    facts.recent_changes = ch;
    let v = versions(&facts.package, run, release);
    secs.push(("Versions".into(), v.iter().map(|(k, x)| format!("{k}: {}", util::pystr(x))).collect::<Vec<_>>().join("\n")));
    facts.versions = v;
    let mut sections: Vec<Section> = secs.into_iter().filter(|(_, t)| !t.trim().is_empty()).map(|(n, t)| Section { name: n, text: redact(&t).trim().to_string() }).collect();
    loop {
        let total: usize = sections.iter().map(|s| clen(&s.text)).sum();
        if total <= CAP_TOTAL {
            break;
        }
        let mut big = 0;
        for (i, s) in sections.iter().enumerate() {
            if clen(&s.text) > clen(&sections[big].text) {
                big = i;
            }
        }
        let len = clen(&sections[big].text);
        let new = format!("…{}", tail(&sections[big].text, 200.max(len / 2)));
        if clen(&new) >= len {
            break; // cannot shrink any further
        }
        sections[big].text = new;
    }
    Context { sections, facts }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn render(sections: &[Section]) -> String {
    sections.iter().map(|s| format!("## {}\n{}", s.name, s.text)).collect::<Vec<_>>().join("\n\n")
}

/// Same, for the JSON form stored in `diagnosis.context`.
pub fn render_json(sections: &Value) -> String {
    sections
        .as_array()
        .map(|a| a.iter().map(|s| format!("## {}\n{}", gs(s, "name"), gs(s, "text"))).collect::<Vec<_>>().join("\n\n"))
        .unwrap_or_default()
}
