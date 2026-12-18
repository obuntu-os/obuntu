//! Opt-in native push hooks for Obuntu Doctor.
//!
//! Config lives at ~/.config/obuntu/doctor-hooks.json (0600, absent by default -> zero network traffic out of the
//! box, preserving CE+ offline-by-default privacy).
//!
//! Webhooks receive a strict zero-PII notification envelope:
//!   {"event_id": "<id>:<count>:<ts>", "event": "problem.new|problem.milestone|problem.test",
//!    "problem": {"id": "<id>", "kind": "crash|unit|error|task", "count": 1, "origin": "obuntu|..."}}
//! No titles, stack traces, logs, paths, command lines, usernames or hostnames ever leave the PC.
//!
//! Delivery goes through `curl` (a hard dependency of obuntu-core) with the URL, the signature header and the body
//! handed over on its STDIN as a config file (`curl -K -`): nothing sensitive ever appears on a command line, curl
//! uses the system CA store, and Doctor itself carries no TLS stack (the daemon stays ~2 MB).

use hmac::{Hmac, KeyInit, Mac};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use sha2::Sha256;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use crate::store::Store;
use crate::util::{self, dumps_compact, dumps_indent, gf, gi, gs, truthy};

pub const DEFAULT_MIN_DELTA: i64 = 10;
pub const DEFAULT_MIN_SECONDS: i64 = 1800;
pub const WEBHOOK_TIMEOUT: u64 = 5;
pub const MAX_META_KEYS: usize = 250;
/// Maximum concurrent background worker threads for async hook delivery (keeps curl + helper tasks well below TasksMax).
pub const MAX_HOOK_WORKERS: usize = 4;
/// Maximum queued async hook batches waiting for a worker before excess events are dropped cleanly.
pub const MAX_HOOK_QUEUE: usize = 32;
const WORKER_IDLE_TIMEOUT: Duration = Duration::from_secs(15);

/// POST `body` with `headers` to `url`; Ok(http status) or Err(why).
pub type Poster = Arc<dyn Fn(&str, &[(String, String)], &[u8]) -> Result<u16, String> + Send + Sync>;
/// Start a local command with these EXTRA environment variables.
pub type Spawner = Arc<dyn Fn(&[String], &HashMap<String, String>) -> Result<(), String> + Send + Sync>;

pub fn load_hooks(path: &Path) -> Value {
    let empty = json!({"webhooks": [], "commands": []});
    if !path.is_file() {
        return empty;
    }
    let Ok(text) = std::fs::read_to_string(path) else { return empty };
    let Ok(Value::Object(raw)) = serde_json::from_str::<Value>(&text) else { return empty };
    let webhooks: Vec<Value> = raw.get("webhooks").and_then(|w| w.as_array()).map(|a| a.iter().filter(|w| w.is_object()).cloned().collect()).unwrap_or_default();
    let commands: Vec<Value> = raw
        .get("commands")
        .and_then(|w| w.as_array())
        .map(|a| a.iter().filter(|c| c.as_array().map(|l| !l.is_empty() && l.iter().all(|x| x.is_string())).unwrap_or(false)).cloned().collect())
        .unwrap_or_default();
    json!({"webhooks": webhooks, "commands": commands})
}

pub fn save_hooks(path: &Path, cfg: &Value) -> std::io::Result<()> {
    let clean = json!({
        "webhooks": cfg.get("webhooks").cloned().unwrap_or(json!([])),
        "commands": cfg.get("commands").cloned().unwrap_or(json!([])),
    });
    util::atomic_write(path, &(dumps_indent(&clean, 2) + "\n"))
}

struct Url {
    scheme: String,
    netloc: String,
    path: String,
    hostname: String,
}

/// `urllib.parse.urlsplit`, enough for scheme / netloc / path / hostname.
fn urlsplit(url: &str) -> Url {
    let url: String = url.trim().chars().filter(|c| !matches!(c, '\t' | '\r' | '\n')).collect();
    let (mut scheme, mut rest) = (String::new(), url.as_str());
    if let Some(i) = url.find(':') {
        let s = &url[..i];
        if !s.is_empty() && s.chars().next().unwrap().is_ascii_alphabetic() && s.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) {
            scheme = s.to_lowercase();
            rest = &url[i + 1..];
        }
    }
    let mut netloc = String::new();
    if let Some(r) = rest.strip_prefix("//") {
        let end = r.find(['/', '?', '#']).unwrap_or(r.len());
        netloc = r[..end].to_string();
        rest = &r[end..];
    }
    let path_end = rest.find(['?', '#']).unwrap_or(rest.len());
    let path = rest[..path_end].to_string();
    let hostport = netloc.rsplit('@').next().unwrap_or("");
    let host = if let Some(r) = hostport.strip_prefix('[') {
        r.split(']').next().unwrap_or("").to_string()
    } else {
        hostport.split(':').next().unwrap_or("").to_string()
    };
    Url { scheme, netloc, path, hostname: host.to_lowercase() }
}

pub fn url_allowed(url: &str) -> bool {
    if url.trim().chars().any(|c| (c as u32) < 0x20 || c == '\x7f') {
        return false;
    }
    let u = urlsplit(url);
    if u.scheme == "https" && !u.netloc.is_empty() {
        return true;
    }
    u.scheme == "http" && ["127.0.0.1", "localhost", "::1"].contains(&u.hostname.as_str())
}

/// Keep scheme + host visible for debugging while masking path tokens, query strings and any user:password.
pub fn redact_url(url: &str) -> String {
    let u = urlsplit(url);
    if u.scheme.is_empty() || u.netloc.is_empty() {
        return "<invalid>".into();
    }
    let segs: Vec<&str> = u.path.split('/').filter(|s| !s.is_empty()).collect();
    let masked = if segs.len() > 1 {
        format!("/{}/***", segs[0])
    } else if !segs.is_empty() {
        "/***".to_string()
    } else {
        String::new()
    };
    let host = u.netloc.rsplit('@').next().unwrap_or("");
    format!("{}://{}{}", u.scheme, host, masked)
}

fn origin_of(problem: &Value) -> String {
    match problem.get("origin") {
        Some(o @ Value::Object(_)) => {
            let s = gs(o, "origin");
            if s.is_empty() { "unknown".into() } else { s.into() }
        }
        Some(Value::String(s)) if !s.is_empty() => s.clone(),
        _ => "unknown".into(),
    }
}

/// Strict zero-PII envelope: only id, kind, count, origin, and event metadata.
pub fn build_payload(problem: &Value, event: &str, now: Option<f64>) -> Value {
    let ts = now.unwrap_or_else(util::now) as i64;
    let pid = match gs(problem, "id") {
        "" => "test".to_string(),
        s => s.to_string(),
    };
    let count = match gi(problem, "count") {
        0 => 1,
        n => n,
    };
    let kind = match gs(problem, "kind") {
        "" => "crash".to_string(),
        s => s.to_string(),
    };
    json!({
        "event_id": format!("{pid}:{count}:{ts}"),
        "event": event,
        "problem": {"id": pid, "kind": kind, "count": count, "origin": origin_of(problem)},
    })
}

pub fn sign_body(secret: &str, body: &[u8]) -> String {
    let mut mac = <Hmac<Sha256> as KeyInit>::new_from_slice(secret.as_bytes()).expect("hmac accepts any key length");
    mac.update(body);
    let hex: String = mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256={hex}")
}

fn hook_key(hook: &Value, idx: usize) -> String {
    let name = gs(hook, "name").trim();
    if !name.is_empty() {
        return format!("hook:{name}");
    }
    let url = gs(hook, "url");
    let basis = if url.is_empty() { idx.to_string() } else { url.to_string() };
    let mut h = Sha1::new();
    h.update(basis.as_bytes());
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    format!("hook:anon-{}", &hex[..8])
}

#[allow(clippy::too_many_arguments)]
fn decide_event(key: &str, pid: &str, count: i64, is_new: bool, min_delta: i64, min_seconds: f64, store: &Store, now: f64) -> Option<&'static str> {
    let mut state = match store.meta(key) {
        Some(Value::Object(m)) => m,
        _ => Default::default(),
    };
    let prev = state.get(pid).filter(|v| v.is_object()).cloned();
    let mut event: Option<&'static str> = None;
    if is_new {
        event = Some("problem.new");
    } else if let Some(prev) = prev {
        let prev_count = gi(&prev, "count");
        let prev_ts = gf(&prev, "ts");
        if (count - prev_count) >= min_delta.max(1) && (now - prev_ts) >= min_seconds.max(0.0) {
            event = Some("problem.milestone");
        }
    } else if count >= min_delta.max(1) {
        event = Some("problem.milestone");
    }
    if event.is_some() {
        state.insert(pid.to_string(), json!({"count": count, "ts": now}));
        // Bound per-hook metadata size
        if state.len() > MAX_META_KEYS {
            let mut oldest: Vec<(String, f64)> = state.iter().map(|(k, v)| (k.clone(), gf(v, "ts"))).collect();
            oldest.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
            let drop = state.len() - MAX_META_KEYS;
            for (k, _) in oldest.into_iter().take(drop) {
                state.shift_remove(&k);
            }
        }
        store.set_meta(key, Value::Object(state));
    }
    event
}

fn log_err(msg: &str) {
    eprintln!("{msg}");
}

fn hook_name(hook: &Value, url: &str) -> String {
    match gs(hook, "name") {
        "" => redact_url(url),
        n => n.to_string(),
    }
}

pub fn deliver_webhook(hook: &Value, payload: &Value, poster: &Poster) -> Value {
    let url = gs(hook, "url").trim().to_string();
    let name = hook_name(hook, &url);
    if !url_allowed(&url) {
        let msg = format!("refused non-HTTPS webhook URL ({})", redact_url(&url));
        log_err(&format!("obuntu-doctor hook[{name}]: {msg}"));
        return json!({"name": name, "ok": false, "error": msg});
    }
    let body = dumps_compact(payload).into_bytes();
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string()), ("User-Agent".to_string(), "obuntu-doctor/1".to_string())];
    let secret = gs(hook, "secret");
    if !secret.is_empty() {
        headers.push(("X-Obuntu-Doctor-Signature".to_string(), sign_body(secret, &body)));
    }
    match poster(&url, &headers, &body) {
        Ok(code) => json!({"name": name, "ok": (200..300).contains(&code), "status": code}),
        Err(err) => {
            log_err(&format!("obuntu-doctor hook[{name}]: delivery failed ({err})"));
            json!({"name": name, "ok": false, "error": err})
        }
    }
}

pub fn default_spawn() -> Spawner {
    Arc::new(|argv: &[String], env: &HashMap<String, String>| {
        let pairs: Vec<(String, String)> = env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        util::spawn_detached(argv, &pairs).map_err(|e| e.to_string())
    })
}

pub fn deliver_command(argv: &Value, problem: &Value, event: &str, spawn: &Spawner) -> Value {
    let Some(list) = argv.as_array().filter(|a| !a.is_empty()) else {
        return json!({"ok": false, "error": "empty command"});
    };
    let argv: Vec<String> = list.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect();
    let mut env = HashMap::new();
    env.insert("OBUNTU_DOCTOR_PROBLEM_ID".to_string(), gs(problem, "id").to_string());
    env.insert("OBUNTU_DOCTOR_EVENT".to_string(), event.to_string());
    env.insert("OBUNTU_DOCTOR_COUNT".to_string(), (match gi(problem, "count") { 0 => 1, n => n }).to_string());
    env.insert("OBUNTU_DOCTOR_KIND".to_string(), match gs(problem, "kind") { "" => "crash".to_string(), k => k.to_string() });
    env.insert("OBUNTU_DOCTOR_ORIGIN".to_string(), origin_of(problem));
    match spawn(&argv, &env) {
        Ok(()) => json!({"ok": true, "command": argv[0]}),
        Err(err) => {
            log_err(&format!("obuntu-doctor hook command[{}]: failed ({err})", argv[0]));
            json!({"ok": false, "command": argv[0], "error": err})
        }
    }
}

/// How hooks are delivered: real curl + real processes in the service, fakes in tests.
#[derive(Clone)]
pub struct Delivery {
    pub poster: Poster,
    pub spawn: Spawner,
    /// Hand webhooks to a background thread (never block the journal loop).
    pub async_mode: bool,
}

impl Delivery {
    pub fn system() -> Delivery {
        Delivery { poster: curl_poster(), spawn: default_spawn(), async_mode: true }
    }
}

type HookJob = Box<dyn FnOnce() + Send + 'static>;

struct PoolState {
    queue: VecDeque<HookJob>,
    workers: usize,
    idle_workers: usize,
    peak_workers: usize,
    dropped: usize,
}

/// Bounded worker pool for async webhook/command delivery: caps concurrent threads and drops excess events cleanly
/// if the queue is full instead of spawning unbounded threads and exhausting systemd `TasksMax`.
pub(crate) struct HookPool {
    max_workers: usize,
    max_queue: usize,
    idle_timeout: Duration,
    state: Arc<(Mutex<PoolState>, Condvar)>,
}

impl HookPool {
    pub(crate) fn new(max_workers: usize, max_queue: usize) -> HookPool {
        HookPool {
            max_workers: max_workers.max(1),
            max_queue: max_queue.max(1),
            idle_timeout: WORKER_IDLE_TIMEOUT,
            state: Arc::new((
                Mutex::new(PoolState {
                    queue: VecDeque::new(),
                    workers: 0,
                    idle_workers: 0,
                    peak_workers: 0,
                    dropped: 0,
                }),
                Condvar::new(),
            )),
        }
    }

    pub(crate) fn enqueue(&self, job: HookJob) -> bool {
        let should_spawn = {
            let mut st = self.state.0.lock().unwrap_or_else(|e| e.into_inner());
            if st.queue.len() >= self.max_queue {
                st.dropped += 1;
                return false;
            }
            st.queue.push_back(job);
            if st.idle_workers == 0 && st.workers < self.max_workers {
                st.workers += 1;
                if st.workers > st.peak_workers {
                    st.peak_workers = st.workers;
                }
                true
            } else {
                false
            }
        };
        if should_spawn {
            let state = Arc::clone(&self.state);
            let idle_timeout = self.idle_timeout;
            let res = std::thread::Builder::new()
                .name("obuntu-doctor-hooks".into())
                .stack_size(256 * 1024)
                .spawn(move || worker_loop(state, idle_timeout));
            if let Err(err) = res {
                let mut st = self.state.0.lock().unwrap_or_else(|e| e.into_inner());
                st.workers = st.workers.saturating_sub(1);
                if st.workers == 0 {
                    let _ = st.queue.pop_back();
                    st.dropped += 1;
                    log_err(&format!("obuntu-doctor hook: cannot start worker thread ({err}); dropping event"));
                    return false;
                }
            }
        }
        self.state.1.notify_one();
        true
    }

    #[cfg(test)]
    pub(crate) fn peak_workers(&self) -> usize {
        self.state.0.lock().unwrap_or_else(|e| e.into_inner()).peak_workers
    }

    #[cfg(test)]
    pub(crate) fn dropped(&self) -> usize {
        self.state.0.lock().unwrap_or_else(|e| e.into_inner()).dropped
    }
}

fn worker_loop(state: Arc<(Mutex<PoolState>, Condvar)>, idle_timeout: Duration) {
    let (lock, cv) = &*state;
    loop {
        let job = {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(job) = st.queue.pop_front() {
                    break Some(job);
                }
                st.idle_workers += 1;
                let (guard, wait_res) = cv.wait_timeout(st, idle_timeout).unwrap_or_else(|e| e.into_inner());
                st = guard;
                st.idle_workers = st.idle_workers.saturating_sub(1);
                if let Some(job) = st.queue.pop_front() {
                    break Some(job);
                }
                if wait_res.timed_out() {
                    st.workers = st.workers.saturating_sub(1);
                    break None;
                }
            }
        };
        let Some(job) = job else {
            return;
        };
        job();
    }
}

fn global_pool() -> &'static HookPool {
    static POOL: OnceLock<HookPool> = OnceLock::new();
    POOL.get_or_init(|| HookPool::new(MAX_HOOK_WORKERS, MAX_HOOK_QUEUE))
}

/// Evaluate configured hooks for one ingested problem and deliver non-blockingly.
pub fn dispatch(problem: &Value, is_new: bool, store: &Store, now: Option<f64>, d: &Delivery) -> Vec<Value> {
    dispatch_with_pool(problem, is_new, store, now, d, global_pool())
}

pub(crate) fn dispatch_with_pool(problem: &Value, is_new: bool, store: &Store, now: Option<f64>, d: &Delivery, pool: &HookPool) -> Vec<Value> {
    let cfg = load_hooks(&store.paths.hooks);
    let webhooks: Vec<Value> = cfg["webhooks"].as_array().cloned().unwrap_or_default();
    let commands: Vec<Value> = cfg["commands"].as_array().cloned().unwrap_or_default();
    if webhooks.is_empty() && commands.is_empty() {
        return vec![];
    }
    let ts = now.unwrap_or_else(util::now);
    let pid = gs(problem, "id").to_string();
    let count = match gi(problem, "count") { 0 => 1, n => n };

    let mut planned_webhooks: Vec<(Value, Value)> = vec![];
    for (idx, hook) in webhooks.iter().enumerate() {
        if hook.get("enabled").map(|v| !truthy(v)).unwrap_or(false) {
            continue;
        }
        let min_delta = hook.get("min_repeat_delta").map(|_| gi(hook, "min_repeat_delta")).unwrap_or(DEFAULT_MIN_DELTA);
        let min_secs = hook.get("min_repeat_seconds").map(|_| gf(hook, "min_repeat_seconds")).unwrap_or(DEFAULT_MIN_SECONDS as f64);
        if let Some(event) = decide_event(&hook_key(hook, idx), &pid, count, is_new, min_delta, min_secs, store, ts) {
            planned_webhooks.push((hook.clone(), build_payload(problem, event, Some(ts))));
        }
    }
    let mut planned_cmds: Vec<(Value, &'static str)> = vec![];
    for (idx, argv) in commands.iter().enumerate() {
        if let Some(event) = decide_event(&format!("cmd:{idx}"), &pid, count, is_new, DEFAULT_MIN_DELTA, DEFAULT_MIN_SECONDS as f64, store, ts) {
            planned_cmds.push((argv.clone(), event));
        }
    }
    if planned_webhooks.is_empty() && planned_cmds.is_empty() {
        return vec![];
    }

    if d.async_mode {
        let webhook_meta: Vec<(String, Value)> = planned_webhooks.iter().map(|(h, p)| (hook_name(h, gs(h, "url")), p["event"].clone())).collect();
        let cmd_meta: Vec<(String, &'static str)> = planned_cmds
            .iter()
            .filter_map(|(argv, ev)| argv.as_array().and_then(|a| a.first()).and_then(|s| s.as_str()).map(|c| (c.to_string(), *ev)))
            .collect();
        let poster = d.poster.clone();
        let spawn = d.spawn.clone();
        let problem_owned = problem.clone();
        let enqueued = pool.enqueue(Box::new(move || {
            for (hook, payload) in planned_webhooks {
                deliver_webhook(&hook, &payload, &poster);
            }
            for (argv, event) in planned_cmds {
                deliver_command(&argv, &problem_owned, event, &spawn);
            }
        }));
        if !enqueued {
            log_err("obuntu-doctor hook: async delivery queue full; dropping event");
        }
        let mut queued: Vec<Value> = webhook_meta
            .into_iter()
            .map(|(name, event)| {
                if enqueued {
                    json!({"name": name, "event": event, "queued": true})
                } else {
                    json!({"name": name, "event": event, "queued": false, "dropped": true})
                }
            })
            .collect();
        for (command, event) in cmd_meta {
            if enqueued {
                queued.push(json!({"command": command, "event": event, "queued": true}));
            } else {
                queued.push(json!({"command": command, "event": event, "queued": false, "dropped": true}));
            }
        }
        return queued;
    }

    let mut results = vec![];
    for (hook, payload) in &planned_webhooks {
        let mut r = deliver_webhook(hook, payload, &d.poster);
        r["event"] = payload["event"].clone();
        results.push(r);
    }
    for (argv, event) in &planned_cmds {
        let mut r = deliver_command(argv, problem, event, &d.spawn);
        r["event"] = json!(event);
        results.push(r);
    }
    results
}

/// Synchronously send a zero-PII test event to enabled hooks (or one named hook).
pub fn test_hooks(problem: Option<&Value>, name: Option<&str>, paths_hooks: &Path, d: &Delivery) -> Vec<Value> {
    let cfg = load_hooks(paths_hooks);
    let prob = problem.cloned().unwrap_or_else(|| json!({"id": "hook-test", "kind": "crash", "count": 1, "origin": {"origin": "obuntu"}}));
    let payload = build_payload(&prob, "problem.test", None);
    let mut results = vec![];
    for hook in cfg["webhooks"].as_array().cloned().unwrap_or_default() {
        if let Some(n) = name {
            if gs(&hook, "name") != n {
                continue;
            }
        } else if hook.get("enabled").map(|v| !truthy(v)).unwrap_or(false) {
            continue;
        }
        let mut r = deliver_webhook(&hook, &payload, &d.poster);
        r["event"] = payload["event"].clone();
        results.push(r);
    }
    if name.is_none() {
        for argv in cfg["commands"].as_array().cloned().unwrap_or_default() {
            let mut r = deliver_command(&argv, &prob, "problem.test", &d.spawn);
            r["event"] = json!("problem.test");
            results.push(r);
        }
    }
    results
}

// ------------------------------------------------------------------------------------------ curl

fn curl_quote(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '"' => o.push_str("\\\""),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            '\x0b' => o.push_str("\\v"),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// The curl config handed over on stdin: URL, headers (incl. the signature) and body never touch argv.
pub fn curl_config(url: &str, headers: &[(String, String)], body: &[u8]) -> String {
    let mut c = String::new();
    c.push_str("silent\nshow-error\n");
    c.push_str(&format!("max-time = {WEBHOOK_TIMEOUT}\nconnect-timeout = {WEBHOOK_TIMEOUT}\n"));
    c.push_str("proto = \"=https,http\"\nrequest = \"POST\"\noutput = \"/dev/null\"\nwrite-out = \"%{http_code}\"\n");
    c.push_str(&format!("url = {}\n", curl_quote(url)));
    for (k, v) in headers {
        c.push_str(&format!("header = {}\n", curl_quote(&format!("{k}: {v}"))));
    }
    c.push_str(&format!("data-binary = {}\n", curl_quote(&String::from_utf8_lossy(body))));
    c
}

/// POST through the system `curl`, with everything sensitive on its stdin.
pub fn curl_poster() -> Poster {
    Arc::new(|url: &str, headers: &[(String, String)], body: &[u8]| {
        let cfg = curl_config(url, headers, body);
        let r = util::run_full(&["curl", "-q", "-K", "-"], Duration::from_secs(WEBHOOK_TIMEOUT + 3), Some(&cfg), None, &[]).map_err(|e| match e {
            util::RunErr::NotFound => "curl is not installed".to_string(),
            util::RunErr::Timeout => "timed out".to_string(),
            util::RunErr::Other(s) => s,
        })?;
        if r.code != 0 {
            let why = r.stderr.trim();
            return Err(if why.is_empty() { format!("curl exited with {}", r.code) } else { why.lines().last().unwrap_or(why).to_string() });
        }
        r.stdout.trim().parse::<u16>().map_err(|_| "no HTTP status from curl".to_string())
    })
}
