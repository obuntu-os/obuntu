//! The problem history: ~/.local/state/obuntu/doctor/problems.json (0600, redacted, size-capped, deletable).
//!
//! Repeats of one problem are grouped (same fingerprint: count goes up, nothing new is shown). A problem that was
//! marked fixed and comes back counts as new again. Pure data + files: no desktop, no network.

use regex::Regex;
use serde_json::{json, Map, Value};
use sha1::{Digest, Sha1};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::AsRawFd;
use std::path::PathBuf;
use std::sync::OnceLock;

use crate::util::{self, dumps, dumps_compact, dumps_indent, gf, gi, gs, head, home_dir};

pub const MAX_PROBLEMS: usize = 200;
pub const MAX_BYTES: usize = 1_000_000;
pub const MAX_EVIDENCE: usize = 6000; // characters of one problem's redacted evidence
pub const KEEP_DAYS: i64 = 30;

#[derive(Clone, Debug)]
pub struct Paths {
    pub state: PathBuf,
    /// $XDG_CONFIG_HOME (or ~/.config) / obuntu
    pub config_dir: PathBuf,
    pub hooks: PathBuf,
}

impl Paths {
    pub fn from_env() -> Paths {
        let state = match util::env_nonempty("OBUNTU_DOCTOR_DIR") {
            Some(b) => PathBuf::from(b),
            None => util::env_nonempty("XDG_STATE_HOME").map(PathBuf::from).unwrap_or_else(|| home_dir().join(".local/state")).join("obuntu").join("doctor"),
        };
        let config_dir = util::env_nonempty("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home_dir().join(".config")).join("obuntu");
        let hooks = util::env_nonempty("OBUNTU_DOCTOR_HOOKS").map(PathBuf::from).unwrap_or_else(|| config_dir.join("doctor-hooks.json"));
        Paths { state, config_dir, hooks }
    }

    /// Everything under one made-up root (tests).
    #[cfg(test)]
    pub fn under(root: &std::path::Path) -> Paths {
        let config_dir = root.join("cfg").join("obuntu");
        Paths { state: root.join("state"), hooks: config_dir.join("doctor-hooks.json"), config_dir }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("doctor.json")
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub enabled: bool,
    pub notify: bool,
    pub keep_days: i64,
}

pub fn load_config(paths: &Paths) -> Config {
    let mut c = Config { enabled: true, notify: true, keep_days: KEEP_DAYS };
    if let Ok(text) = std::fs::read_to_string(paths.config_file()) {
        if let Ok(Value::Object(m)) = serde_json::from_str::<Value>(&text) {
            if let Some(v) = m.get("enabled") {
                c.enabled = util::truthy(v);
            }
            if let Some(v) = m.get("notify") {
                c.notify = util::truthy(v);
            }
            if let Some(v) = m.get("keep_days") {
                c.keep_days = match v {
                    Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(KEEP_DAYS),
                    Value::String(s) => s.trim().parse().unwrap_or(KEEP_DAYS),
                    Value::Bool(b) => *b as i64,
                    _ => KEEP_DAYS,
                };
            }
        }
    }
    c
}

pub fn save_config(paths: &Paths, c: &Config) -> std::io::Result<()> {
    let v = json!({"enabled": c.enabled, "notify": c.notify, "keep_days": c.keep_days});
    util::atomic_write(&paths.config_file(), &dumps_indent(&v, 1))
}

/// Make 'Update 42 failed at 10:31' and 'Update 43 failed at 11:02' the same problem.
pub fn normalise(text: &str) -> String {
    static A: OnceLock<Regex> = OnceLock::new();
    static B: OnceLock<Regex> = OnceLock::new();
    let a = A.get_or_init(|| Regex::new(r"0x[0-9a-fA-F]+|\b\d+\b").unwrap());
    let b = B.get_or_init(|| Regex::new(r"\s+").unwrap());
    let t = a.replace_all(&text.to_lowercase(), "#").into_owned();
    head(b.replace_all(&t, " ").trim(), 120)
}

pub fn fingerprint(kind: &str, subject: &str, extra: &str) -> String {
    let mut h = Sha1::new();
    h.update(format!("{}|{}|{}", kind, subject.to_lowercase(), normalise(extra)).as_bytes());
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    head(&hex, 10)
}

pub struct Store {
    pub root: PathBuf,
    pub file: PathBuf,
    lock: PathBuf,
    pub paths: Paths,
}

#[allow(dead_code)]
struct Guard(std::fs::File); // dropping it closes the descriptor, which releases the flock

impl Store {
    pub fn new(paths: Paths) -> Store {
        let root = paths.state.clone();
        Store { file: root.join("problems.json"), lock: root.join(".lock"), root, paths }
    }

    pub fn config(&self) -> Config {
        load_config(&self.paths)
    }

    fn locked(&self) -> Option<Guard> {
        let _ = util::mkdir_private(&self.root);
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.root, std::fs::Permissions::from_mode(0o700));
        }
        let f = std::fs::OpenOptions::new().read(true).write(true).create(true).mode(0o600).open(&self.lock).ok()?;
        unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) };
        Some(Guard(f))
    }

    fn read(&self) -> Value {
        if let Ok(text) = std::fs::read_to_string(&self.file) {
            if let Ok(d @ Value::Object(_)) = serde_json::from_str::<Value>(&text) {
                if d.get("problems").map(|p| p.is_object()).unwrap_or(false) {
                    return d;
                }
            }
        }
        json!({"version": 1, "problems": {}, "meta": {}})
    }

    fn write(&self, d: &mut Value) {
        self.trim(d);
        let _ = util::atomic_write(&self.file, &dumps_compact(d));
    }

    fn trim(&self, d: &mut Value) {
        let keep_days = self.config().keep_days;
        let cutoff = util::now() - (keep_days * 86400) as f64;
        let Some(probs) = d.get_mut("problems").and_then(|p| p.as_object_mut()) else { return };
        let old: Vec<String> = probs.iter().filter(|(_, p)| gf(p, "last_seen") < cutoff && gs(p, "status") != "new").map(|(k, _)| k.clone()).collect();
        for pid in old {
            self.drop_files(&pid);
            probs.shift_remove(&pid);
        }
        // size caps: oldest handled problems go first, new ones last
        let mut order: Vec<String> = probs.keys().cloned().collect();
        order.sort_by(|a, b| {
            let (pa, pb) = (&probs[a], &probs[b]);
            let ka = (gs(pa, "status") == "new", gf(pa, "last_seen"));
            let kb = (gs(pb, "status") == "new", gf(pb, "last_seen"));
            ka.0.cmp(&kb.0).then(ka.1.partial_cmp(&kb.1).unwrap_or(std::cmp::Ordering::Equal))
        });
        let mut idx = 0;
        loop {
            let n = d["problems"].as_object().map(|m| m.len()).unwrap_or(0);
            let too_big = n > MAX_PROBLEMS || (n > 1 && dumps(d).len() > MAX_BYTES);
            if !too_big || idx >= order.len() {
                break;
            }
            let victim = order[idx].clone();
            idx += 1;
            self.drop_files(&victim);
            if let Some(m) = d["problems"].as_object_mut() {
                m.shift_remove(&victim);
            }
        }
    }

    // -- API --------------------------------------------------------------------------------
    pub fn all(&self) -> Vec<Value> {
        let d = self.read();
        let mut v: Vec<Value> = d["problems"].as_object().map(|m| m.values().cloned().collect()).unwrap_or_default();
        v.sort_by(|a, b| gf(b, "last_seen").partial_cmp(&gf(a, "last_seen")).unwrap_or(std::cmp::Ordering::Equal));
        v
    }

    pub fn get(&self, pid: &str) -> Option<Value> {
        let d = self.read();
        let m = d["problems"].as_object()?;
        if let Some(p) = m.get(pid) {
            return Some(p.clone());
        }
        let hits: Vec<&Value> = if pid.chars().count() >= 4 { m.iter().filter(|(k, _)| k.starts_with(pid)).map(|(_, v)| v).collect() } else { vec![] };
        if hits.len() == 1 {
            Some(hits[0].clone())
        } else {
            None
        }
    }

    /// Add one (already redacted) event. Returns (problem, is_new): is_new is true for a problem never seen, or
    /// one that was fixed and has come back.
    pub fn record(&self, ev: &Value, now: Option<f64>) -> (Value, bool) {
        let now = now.filter(|n| *n != 0.0).unwrap_or_else(util::now);
        let _g = self.locked();
        let mut d = self.read();
        let pid = gs(ev, "fp").to_string();
        let existing = d["problems"].get(&pid).cloned();
        let is_new = existing.as_ref().map(|p| gs(p, "status") == "fixed").unwrap_or(true);
        let mut p = match existing {
            None => json!({"id": pid, "first_seen": now, "count": 0, "status": "new", "fixes_applied": [], "reports": []}),
            Some(mut p) => {
                if gs(&p, "status") == "fixed" {
                    let reg = gi(&p, "regressed") + 1;
                    p["status"] = json!("new");
                    p["regressed"] = json!(reg);
                    p["diagnosis"] = Value::Null;
                }
                p
            }
        };
        for k in ["kind", "title", "subject", "unit", "origin", "source"] {
            if let Some(v) = ev.get(k) {
                p[k] = v.clone();
            }
        }
        p["last_seen"] = json!(now);
        let add = if ev.get("count").is_some() { gi(ev, "count") } else { 1 };
        p["count"] = json!(gi(&p, "count") + add);
        if let Some(Value::Object(evid)) = ev.get("evidence") {
            let m: Map<String, Value> = evid.iter().map(|(k, v)| (k.clone(), Value::String(head(&util::pystr(v), MAX_EVIDENCE)))).collect();
            p["evidence"] = Value::Object(m);
        }
        d["problems"][&pid] = p.clone();
        self.write(&mut d);
        (p, is_new)
    }

    pub fn update(&self, pid: &str, fields: Vec<(&str, Value)>) -> Option<Value> {
        let _g = self.locked();
        let mut d = self.read();
        let p = d["problems"].get_mut(pid)?;
        for (k, v) in fields {
            p[k] = v;
        }
        let out = p.clone();
        self.write(&mut d);
        Some(out)
    }

    pub fn append(&self, pid: &str, key: &str, item: Value) {
        if let Some(p) = self.get(pid) {
            let mut list: Vec<Value> = p.get(key).and_then(|v| v.as_array()).cloned().unwrap_or_default();
            let start = list.len().saturating_sub(19);
            let mut list: Vec<Value> = list.split_off(start);
            list.push(item);
            self.update(pid, vec![(key, Value::Array(list))]);
        }
    }

    pub fn meta(&self, key: &str) -> Option<Value> {
        self.read().get("meta").and_then(|m| m.get(key)).cloned()
    }

    pub fn set_meta(&self, key: &str, value: Value) {
        let _g = self.locked();
        let mut d = self.read();
        if !d.get("meta").map(|m| m.is_object()).unwrap_or(false) {
            d["meta"] = json!({});
        }
        d["meta"][key] = value;
        self.write(&mut d);
    }

    fn drop_files(&self, pid: &str) {
        let dir = self.root.join("drafts");
        if let Ok(rd) = std::fs::read_dir(&dir) {
            let pre = format!("{pid}.");
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with(&pre) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }

    /// Delete one problem (and its drafts), or everything when pid is None. Returns how many.
    pub fn forget(&self, pid: Option<&str>) -> usize {
        let _g = self.locked();
        let mut d = self.read();
        let ids: Vec<String> = match pid {
            None => d["problems"].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default(),
            Some(p) => {
                if d["problems"].get(p).is_some() {
                    vec![p.to_string()]
                } else {
                    vec![]
                }
            }
        };
        for i in &ids {
            self.drop_files(i);
            if let Some(m) = d["problems"].as_object_mut() {
                m.shift_remove(i);
            }
        }
        if pid.is_none() {
            d["meta"] = json!({});
        }
        self.write(&mut d);
        ids.len()
    }

    // -- drafts (report text the owner may edit) ------------------------------------------------
    pub fn save_draft(&self, pid: &str, name: &str, text: &str) -> PathBuf {
        let p = self.root.join("drafts").join(format!("{pid}.{name}"));
        let _ = util::atomic_write(&p, text);
        p
    }

    pub fn load_draft(&self, pid: &str, name: &str) -> Option<String> {
        std::fs::read_to_string(self.root.join("drafts").join(format!("{pid}.{name}"))).ok()
    }
}
