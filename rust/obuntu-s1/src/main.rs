//! obuntu-s1: Obuntu's tiny on-device router and voice-command classifier.
//!
//! One MiniLM encoder, four heads: route (act/type/answer/…), perception (none/atspi/vision),
//! job (which bigger model to escalate to) and intent (~760 Obuntu actions). Runs on the CPU in a
//! few milliseconds through the system ONNX Runtime. Slot filling (numbers, app names…) stays in
//! deterministic code on the caller's side.
//!
//!   obuntu-s1 classify "turn the volume up to 40"     one JSON line
//!   obuntu-s1 serve                                    JSON line per stdin line (keeps the model loaded)
//!   obuntu-s1 daemon [--socket P] [--idle-exit SECS]   one resident model for every caller of this user
//!                                                      ($XDG_RUNTIME_DIR/obuntu/s1.sock, mode 0600, JSON lines;
//!                                                      `classify` uses it automatically when it is up)
//!   obuntu-s1 info                                     where the model is and whether it loads
//!
//! Model dir: $OBUNTU_S1_DIR, else ~/.local/share/obuntu/models/s1, else /usr/share/obuntu/models/s1 (s1.int8.onnx, tokenizer.json, labels.json).
//! Runtime: $ORT_DYLIB_PATH, else the system libonnxruntime.so.

use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use ort::session::{builder::GraphOptimizationLevel, Session};
use ort::value::Tensor;
use serde::{Deserialize, Serialize};
use tokenizers::Tokenizer;

const DEFAULT_DIR: &str = "/usr/share/obuntu/models/s1";
const ORT_CANDIDATES: &[&str] = &[
    "/usr/lib/x86_64-linux-gnu/libonnxruntime.so",
    "/usr/lib/aarch64-linux-gnu/libonnxruntime.so",
    "/usr/lib/x86_64-linux-gnu/libonnxruntime.so.1.23",
    "/usr/lib/aarch64-linux-gnu/libonnxruntime.so.1.23",
    "/usr/lib/libonnxruntime.so",
];

#[derive(Deserialize)]
struct Labels {
    route: Vec<String>,
    perception: Vec<String>,
    job: Vec<String>,
    intent: Vec<String>,
    max_len: usize,
}

#[derive(Serialize, Debug, PartialEq)]
struct Pick {
    label: String,
    p: f32,
}

#[derive(Serialize, Debug)]
struct Output {
    text: String,
    route: Pick,
    perception: Pick,
    needs_screen: bool,
    job: Pick,
    intent: Pick,
    alternatives: Vec<Pick>,
    ms: f64,
}

struct S1 {
    session: Session,
    tok: Tokenizer,
    labels: Labels,
}

/// The process's one ONNX Runtime environment. ort allows a single one per process, so a second model
/// (the daemon after an update) has to share it.
fn runtime() -> Result<ort::environment::Environment, String> {
    static ENV: Mutex<Option<ort::environment::Environment>> = Mutex::new(None);
    let mut env = ENV.lock().map_err(|_| "ONNX Runtime: failed to start earlier")?;
    if let Some(e) = env.as_ref() {
        return Ok(e.clone());
    }
    let lib = ort_library().ok_or("ONNX Runtime not found: install libonnxruntime1.23 (or set ORT_DYLIB_PATH)")?;
    let new = ort::init_from(&lib)
        .map_err(|e| format!("could not load ONNX Runtime from {}: {e}", lib.display()))?
        .with_name("obuntu-s1")
        .build()
        .map_err(|e| format!("ONNX Runtime: {e}"))?;
    Ok(env.insert(new).clone())
}

/// $OBUNTU_S1_DIR, else the user's own copy (~/.local/share/obuntu/models/s1, what `obuntu-model-fetch s1`
/// installs), else the system one.
fn model_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("OBUNTU_S1_DIR") {
        return PathBuf::from(d);
    }
    if let Some(home) = std::env::var_os("HOME") {
        let mine = Path::new(&home).join(".local/share/obuntu/models/s1");
        if mine.join("s1.int8.onnx").exists() {
            return mine;
        }
    }
    PathBuf::from(DEFAULT_DIR)
}

fn ort_library() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("ORT_DYLIB_PATH") {
        return Some(PathBuf::from(p));
    }
    ORT_CANDIDATES.iter().map(PathBuf::from).find(|p| p.exists())
}

/// Highest-probability entry, or None for an empty/mismatched head.
fn top(probs: &[f32], names: &[String]) -> Option<Pick> {
    let (i, p) = probs
        .iter()
        .take(names.len())
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))?;
    Some(Pick { label: names[i].clone(), p: *p })
}

fn top_n(probs: &[f32], names: &[String], n: usize) -> Vec<Pick> {
    let mut idx: Vec<usize> = (0..probs.len().min(names.len())).collect();
    idx.sort_by(|a, b| probs[*b].partial_cmp(&probs[*a]).unwrap_or(std::cmp::Ordering::Equal));
    idx.into_iter().take(n).map(|i| Pick { label: names[i].clone(), p: probs[i] }).collect()
}

/// Ubuntu's libonnxruntime registers the ONNX operator schemas twice and prints ~1,250
/// "Schema error" lines to stderr on every load. Silence stderr while loading only.
struct QuietStderr(i32);

impl QuietStderr {
    fn new() -> Self {
        // SAFETY: plain fd juggling on our own process; restored in Drop.
        unsafe {
            let saved = libc::dup(2);
            let null = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
            if saved >= 0 && null >= 0 {
                libc::dup2(null, 2);
            }
            if null >= 0 {
                libc::close(null);
            }
            QuietStderr(saved)
        }
    }
}

impl Drop for QuietStderr {
    fn drop(&mut self) {
        if self.0 >= 0 {
            // SAFETY: restores the descriptor saved in new().
            unsafe {
                libc::dup2(self.0, 2);
                libc::close(self.0);
            }
        }
    }
}

impl S1 {
    fn load(dir: &Path) -> Result<Self, String> {
        let _quiet = if std::env::var_os("OBUNTU_S1_DEBUG").is_some() { None } else { Some(QuietStderr::new()) };
        let env = runtime()?;
        let labels: Labels = serde_json::from_slice(
            &std::fs::read(dir.join("labels.json")).map_err(|e| format!("{}: {e}", dir.join("labels.json").display()))?,
        )
        .map_err(|e| format!("labels.json: {e}"))?;
        // tokenizer.json carries its own truncation (max_len) and no padding for a single input.
        let tok = tokenizers::from_file(dir.join("tokenizer.json")).map_err(|e| format!("tokenizer.json: {e}"))?;
        let s = |e: ort::Error<ort::session::builder::SessionBuilder>| e.to_string();
        let session = Session::builder(&env)
            .map_err(|e| e.to_string())?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(s)?
            .with_intra_threads(2)
            .map_err(s)?
            .with_inter_threads(1)
            .map_err(s)?
            .commit_from_file(dir.join("s1.int8.onnx"))
            .map_err(|e| format!("s1.int8.onnx: {e}"))?;
        Ok(S1 { session, tok, labels })
    }

    fn classify(&mut self, text: &str) -> Result<Output, String> {
        let t0 = Instant::now();
        let enc = self
            .tok
            .encode(text, &tokenizers::EncodeOptions::default())
            .wait()
            .map_err(|e| format!("tokenize: {e}"))?
            .pop()
            .ok_or("tokenize: no output")?;
        let ids: Vec<i64> = enc.ids().iter().take(self.labels.max_len).map(|&x| x as i64).collect();
        let n = ids.len();
        let mask: Vec<i64> = vec![1; n]; // one unpadded input: every token is real
        let ids = Tensor::from_array(([1usize, n], ids)).map_err(|e| e.to_string())?;
        let mask = Tensor::from_array(([1usize, n], mask)).map_err(|e| e.to_string())?;
        let out = self
            .session
            .run(ort::inputs!["input_ids" => ids, "attention_mask" => mask])
            .map_err(|e| format!("inference: {e}"))?;
        let head = |name: &str| -> Result<Vec<f32>, String> {
            let (_shape, data) = out[name].try_extract_tensor::<f32>().map_err(|e| format!("{name}: {e}"))?;
            Ok(data.to_vec())
        };
        let (r, p, j, i) = (head("route")?, head("perception")?, head("job")?, head("intent")?);
        let l = &self.labels;
        let perception = top(&p, &l.perception).ok_or("empty perception head")?;
        Ok(Output {
            text: text.to_string(),
            route: top(&r, &l.route).ok_or("empty route head")?,
            needs_screen: perception.label != "none",
            perception,
            job: top(&j, &l.job).ok_or("empty job head")?,
            intent: top(&i, &l.intent).ok_or("empty intent head")?,
            alternatives: top_n(&i, &l.intent, 3).into_iter().skip(1).collect(),
            ms: t0.elapsed().as_secs_f64() * 1000.0,
        })
    }
}


// ------------------------------------------------------------------ resident daemon

/// `$OBUNTU_S1_SOCKET`, else `$XDG_RUNTIME_DIR/obuntu/s1.sock`.
fn socket_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("OBUNTU_S1_SOCKET") {
        return Some(PathBuf::from(p));
    }
    let rt = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_dir())?;
    Some(rt.join("obuntu/s1.sock"))
}

/// Reply to a control message (`{"op":"ping"}`), or None when the line is request text.
fn control_reply(line: &str) -> Option<String> {
    let line = line.trim();
    if !line.starts_with("{\"op\":") {
        return None;
    }
    let op = serde_json::from_str::<serde_json::Value>(line).ok().and_then(|v| v["op"].as_str().map(String::from));
    Some(match op.as_deref() {
        Some("ping") => serde_json::json!({"ok": true, "pid": std::process::id()}).to_string(),
        _ => serde_json::json!({"error": "unknown op"}).to_string(),
    })
}

/// One text line -> one JSON line.
fn answer_line(s1: &mut S1, line: &str) -> String {
    if let Some(r) = control_reply(line) {
        return r;
    }
    match s1.classify(line.trim()) {
        Ok(o) => serde_json::to_string(&o).expect("json"),
        Err(e) => serde_json::json!({"error": e}).to_string(),
    }
}

/// Ask a running daemon; None when there is none (or it fails): the caller loads the model itself.
fn ask_daemon(sock: &Path, text: &str) -> Option<String> {
    let mut c = UnixStream::connect(sock).ok()?;
    c.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    writeln!(c, "{text}").ok()?;
    let mut line = String::new();
    BufReader::new(c).read_line(&mut line).ok()?;
    (!line.trim().is_empty() && !line.contains("\"error\"")).then(|| line.trim().to_string())
}

/// When each file of the bundle last changed.
type Stamp = [Option<SystemTime>; 3];

fn model_stamp(dir: &Path) -> Stamp {
    ["s1.int8.onnx", "labels.json", "tokenizer.json"]
        .map(|f| std::fs::metadata(dir.join(f)).and_then(|m| m.modified()).ok())
}

/// A loaded model that follows its folder: an update is picked up without restarting the daemon.
struct Shared<M> {
    model: M,
    dir: PathBuf,
    stamp: Stamp,
}

impl<M> Shared<M> {
    /// Load the model again if its files changed. If that fails the old one stays, the reason goes to the
    /// log, and the next try is when the files change again (not on every request).
    fn refresh(&mut self, load: impl Fn(&Path) -> Result<M, String>) {
        let now = model_stamp(&self.dir);
        if now == self.stamp || now.contains(&None) {
            return;
        }
        self.stamp = now;
        match load(&self.dir) {
            Ok(m) => self.model = m,
            Err(e) => {
                let _ = writeln!(std::io::stderr(), "obuntu-s1: new model not loaded, keeping the old one: {e}");
            }
        }
    }
}

fn run_daemon(args: &[String]) -> Result<(), String> {
    let mut sock = socket_path().ok_or("no $XDG_RUNTIME_DIR: pass --socket PATH")?;
    let mut idle = 0u64;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--socket" => sock = PathBuf::from(it.next().ok_or("--socket needs a path")?),
            "--idle-exit" => idle = it.next().and_then(|v| v.parse().ok()).ok_or("--idle-exit needs seconds")?,
            other => return Err(format!("unknown option {other}")),
        }
    }
    if ask_daemon(&sock, r#"{"op":"ping"}"#).is_some() {
        return Ok(()); // already running for this user
    }
    if let Some(parent) = sock.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
    }
    let dir = model_dir();
    let stamp = model_stamp(&dir); // before loading, so a change during the load is noticed
    let loaded = S1::load(&dir)?;
    if ask_daemon(&sock, r#"{"op":"ping"}"#).is_some() {
        return Ok(()); // another one won the race while the model was loading
    }
    let _ = std::fs::remove_file(&sock);
    let shared = Arc::new(Mutex::new(Shared { model: loaded, dir, stamp }));
    // SAFETY: umask is process-wide and only changed before the socket exists, so it is created 0600.
    let old = unsafe { libc::umask(0o177) };
    let listener = UnixListener::bind(&sock).map_err(|e| format!("{}: {e}", sock.display()));
    unsafe { libc::umask(old) };
    let listener = listener?;
    let fd = listener.as_raw_fd();
    let last = Arc::new(Mutex::new(Instant::now()));
    loop {
        let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let wait_ms = if idle > 0 { 5000 } else { -1 };
        // SAFETY: one valid pollfd for a descriptor we own.
        let n = unsafe { libc::poll(&mut p, 1, wait_ms) };
        if n == 0 {
            if idle > 0 && last.lock().map(|l| l.elapsed().as_secs() >= idle).unwrap_or(false) {
                let _ = std::fs::remove_file(&sock);
                return Ok(());
            }
            continue;
        }
        let Ok((conn, _)) = listener.accept() else { continue };
        let (shared, last) = (Arc::clone(&shared), Arc::clone(&last));
        std::thread::spawn(move || {
            let _ = conn.set_read_timeout(Some(Duration::from_secs(30)));
            let mut out = match conn.try_clone() {
                Ok(c) => c,
                Err(_) => return,
            };
            for line in BufReader::new(conn).lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                if let Ok(mut l) = last.lock() {
                    *l = Instant::now();
                }
                let reply = match shared.lock() {
                    Ok(mut g) => {
                        g.refresh(S1::load);
                        answer_line(&mut g.model, &line)
                    }
                    Err(_) => serde_json::json!({"error": "daemon state poisoned"}).to_string(),
                };
                if writeln!(out, "{reply}").and_then(|_| out.flush()).is_err() {
                    break;
                }
            }
        });
    }
}

fn fail(msg: &str) -> ! {
    let _ = writeln!(std::io::stderr(), "obuntu-s1: {msg}");
    std::process::exit(2)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("help");
    match cmd {
        "--version" | "-V" => println!("obuntu-s1 {}", env!("CARGO_PKG_VERSION")),
        "info" => {
            let dir = model_dir();
            let lib = ort_library();
            let loaded = S1::load(&dir).map(|_| "ok".to_string()).unwrap_or_else(|e| e);
            println!(
                "{}",
                serde_json::json!({"model_dir": dir, "onnxruntime": lib, "load": loaded})
            );
        }
        "classify" => {
            let text = args[1..].join(" ");
            if text.trim().is_empty() {
                fail("usage: obuntu-s1 classify TEXT");
            }
            // A resident daemon (obuntu-s1 daemon / the user service) answers in ~1 ms instead of a 400 ms load.
            if std::env::var_os("OBUNTU_S1_NO_DAEMON").is_none() {
                if let Some(reply) = socket_path().and_then(|p| ask_daemon(&p, &text)) {
                    println!("{reply}");
                    return;
                }
            }
            let mut s1 = S1::load(&model_dir()).unwrap_or_else(|e| fail(&e));
            let out = s1.classify(&text).unwrap_or_else(|e| fail(&e));
            println!("{}", serde_json::to_string(&out).expect("json"));
        }
        "daemon" => {
            if let Err(e) = run_daemon(&args[1..]) {
                fail(&e);
            }
        }
        "serve" => {
            let mut s1 = S1::load(&model_dir()).unwrap_or_else(|e| fail(&e));
            let stdin = std::io::stdin();
            let mut stdout = std::io::stdout().lock();
            for line in stdin.lock().lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                let reply = match s1.classify(line.trim()) {
                    Ok(o) => serde_json::to_string(&o).expect("json"),
                    Err(e) => serde_json::json!({"error": e}).to_string(),
                };
                if writeln!(stdout, "{reply}").and_then(|_| stdout.flush()).is_err() {
                    break;
                }
            }
        }
        _ => {
            println!("obuntu-s1 classify TEXT | serve | daemon [--socket P] [--idle-exit SECS] | info | --version");
            if cmd != "help" && cmd != "--help" && cmd != "-h" {
                std::process::exit(2);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn top_picks_highest_and_ignores_extra_logits() {
        let n = names(&["a", "b", "c"]);
        assert_eq!(top(&[0.1, 0.7, 0.2, 0.99], &n), Some(Pick { label: "b".into(), p: 0.7 }));
        assert_eq!(top(&[], &n), None);
    }

    #[test]
    fn top_n_is_sorted() {
        let n = names(&["a", "b", "c"]);
        let t = top_n(&[0.2, 0.5, 0.3], &n, 2);
        assert_eq!(t.iter().map(|p| p.label.as_str()).collect::<Vec<_>>(), ["b", "c"]);
    }

    #[test]
    fn control_messages_and_request_text_are_told_apart() {
        assert!(control_reply(r#"{"op":"ping"}"#).unwrap().contains("\"ok\":true"));
        assert!(control_reply(r#"{"op":"nope"}"#).unwrap().contains("error"));
        assert_eq!(control_reply("turn the volume up"), None);
        assert_eq!(control_reply("{ not a control line"), None);
    }

    #[test]
    fn daemon_answers_over_a_socket_and_a_stale_socket_is_ignored() {
        let dir = std::env::temp_dir().join(format!("obuntu-s1-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("s1.sock");
        assert_eq!(ask_daemon(&sock, "x"), None); // no socket at all
        let l = UnixListener::bind(&sock).unwrap();
        let t = std::thread::spawn(move || {
            let (c, _) = l.accept().unwrap();
            let mut out = c.try_clone().unwrap();
            for line in BufReader::new(c).lines().map_while(Result::ok) {
                writeln!(out, "{}", control_reply(&line).unwrap_or_else(|| "{\"echo\":1}".into())).unwrap();
            }
        });
        assert!(ask_daemon(&sock, r#"{"op":"ping"}"#).unwrap().contains("ok"));
        t.join().unwrap();
        assert_eq!(ask_daemon(&sock, "x"), None); // listener gone: stale file, no answer, no hang
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_changed_model_is_loaded_once_and_a_broken_one_keeps_the_old() {
        let dir = std::env::temp_dir().join(format!("obuntu-s1-reload-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let write = |text: &str, secs: u64| {
            for f in ["s1.int8.onnx", "labels.json", "tokenizer.json"] {
                std::fs::write(dir.join(f), text).unwrap();
                let f = std::fs::File::options().write(true).open(dir.join(f)).unwrap();
                f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs)).unwrap();
            }
        };
        let tries = std::cell::Cell::new(0);
        let load = |d: &Path| {
            tries.set(tries.get() + 1);
            let t = std::fs::read_to_string(d.join("s1.int8.onnx")).unwrap();
            if t == "broken" { Err(t) } else { Ok(t) }
        };
        write("one", 2000);
        let mut s = Shared { model: "one".to_string(), stamp: model_stamp(&dir), dir: dir.clone() };
        s.refresh(load);
        assert_eq!((s.model.as_str(), tries.get()), ("one", 0));
        write("two", 1000); // a release archive can carry an older date than the installed file
        s.refresh(load);
        s.refresh(load);
        assert_eq!((s.model.as_str(), tries.get()), ("two", 1));
        write("broken", 3000);
        s.refresh(load);
        s.refresh(load);
        assert_eq!((s.model.as_str(), tries.get()), ("two", 2));
        write("three", 4000);
        s.refresh(load);
        assert_eq!((s.model.as_str(), tries.get()), ("three", 3));
        std::fs::remove_dir_all(&dir).unwrap();
        s.refresh(load); // folder gone in the middle of an update
        assert_eq!((s.model.as_str(), tries.get()), ("three", 3));
    }

    /// Runs only where the trained model and the system ONNX Runtime are present (never in CI).
    #[test]
    fn real_model_when_available() {
        let dir = std::env::var_os("OBUNTU_S1_TEST_DIR").map(PathBuf::from);
        let Some(dir) = dir.filter(|d| d.join("s1.int8.onnx").exists()) else { return };
        if ort_library().is_none() {
            return;
        }
        drop(S1::load(&dir).expect("load"));
        let mut s1 = S1::load(&dir).expect("a second load in the same process");
        let o = s1.classify("turn the volume up").expect("classify");
        assert_eq!(o.route.label, "act");
        assert!(o.intent.label.contains("volume"), "{:?}", o.intent);
        let o = s1.classify("open firefox and then find my last invoice email and reply to it").expect("classify");
        assert_ne!(o.route.label, "act", "multi-step should not be a single action: {:?}", o.route);
    }
}
