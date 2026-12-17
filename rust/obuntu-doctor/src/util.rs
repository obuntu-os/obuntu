//! Small shared helpers: JSON access/printing that matches Python's `json.dumps`, running programs with a
//! timeout, local-time conversions and char-aware string slicing.

use serde::Serialize;
use serde_json::ser::Formatter;
use serde_json::Value;
use std::ffi::{CStr, CString};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub type Runner<'a> = &'a dyn Fn(&[&str]) -> String;

pub static NULL: Value = Value::Null;

// ------------------------------------------------------------------------------------------ time

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn localtime(ts: f64) -> libc::tm {
    let t: libc::time_t = ts as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    tm
}

/// `time.strftime(fmt, time.localtime(ts))`
pub fn strftime(fmt: &str, ts: f64) -> String {
    let tm = localtime(ts);
    let cfmt = match CString::new(fmt) {
        Ok(c) => c,
        Err(_) => return String::new(),
    };
    let mut buf = vec![0u8; 256];
    let n = unsafe { libc::strftime(buf.as_mut_ptr() as *mut libc::c_char, buf.len(), cfmt.as_ptr(), &tm) };
    buf.truncate(n);
    String::from_utf8_lossy(&buf).into_owned()
}

/// `time.mktime((y, mo, d, h, mi, s, 0, 0, -1))`
pub fn mktime(y: i32, mo: i32, d: i32, h: i32, mi: i32, s: i32) -> f64 {
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = y - 1900;
    tm.tm_mon = mo - 1;
    tm.tm_mday = d;
    tm.tm_hour = h;
    tm.tm_min = mi;
    tm.tm_sec = s;
    tm.tm_isdst = -1;
    unsafe { libc::mktime(&mut tm) as f64 }
}

/// `time.mktime(time.strptime(text, fmt))`; None when `text` does not match `fmt` completely.
pub fn strptime_local(text: &str, fmt: &str) -> Option<f64> {
    let (ct, cf) = (CString::new(text).ok()?, CString::new(fmt).ok()?);
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let end = unsafe { libc::strptime(ct.as_ptr(), cf.as_ptr(), &mut tm) };
    if end.is_null() || unsafe { *end } != 0 {
        return None;
    }
    tm.tm_isdst = -1;
    Some(unsafe { libc::mktime(&mut tm) } as f64)
}

// ------------------------------------------------------------------------------------------ strings

pub fn clen(s: &str) -> usize {
    s.chars().count()
}

/// `s[:n]`
pub fn head(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// `s[-n:]`
pub fn tail(s: &str, n: usize) -> String {
    let len = clen(s);
    if len <= n {
        s.to_string()
    } else {
        s.chars().skip(len - n).collect()
    }
}

/// `os.path.basename`
pub fn basename(p: &str) -> String {
    p.rsplit('/').next().unwrap_or("").to_string()
}

/// Python's `str.splitlines()` (no line ends kept).
pub fn splitlines(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\r' => {
                if it.peek() == Some(&'\n') {
                    it.next();
                }
                out.push(std::mem::take(&mut cur));
            }
            '\n' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}' => {
                out.push(std::mem::take(&mut cur));
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

pub fn home_dir() -> PathBuf {
    if let Ok(h) = std::env::var("HOME") {
        if !h.is_empty() {
            return PathBuf::from(h);
        }
    }
    let mut buf = vec![0 as libc::c_char; 4096];
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut res: *mut libc::passwd = std::ptr::null_mut();
    let rc = unsafe { libc::getpwuid_r(libc::getuid(), &mut pw, buf.as_mut_ptr(), buf.len(), &mut res) };
    if rc == 0 && !res.is_null() && !pw.pw_dir.is_null() {
        return PathBuf::from(unsafe { CStr::from_ptr(pw.pw_dir) }.to_string_lossy().into_owned());
    }
    PathBuf::from("/")
}

/// An env var that is set and non-empty (`os.environ.get(k) or fallback`).
pub fn env_nonempty(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

// ------------------------------------------------------------------------------------------ json

pub fn gv<'a>(v: &'a Value, k: &str) -> &'a Value {
    v.get(k).unwrap_or(&NULL)
}

/// A string field ("" when missing or not a string).
pub fn gs<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("")
}

pub fn gf(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0)
}

pub fn gi(v: &Value, k: &str) -> i64 {
    match v.get(k) {
        Some(x) => x.as_i64().or_else(|| x.as_f64().map(|f| f as i64)).unwrap_or(0),
        None => 0,
    }
}

/// Python truthiness of a JSON value.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Python `str(x)` for the JSON scalars Doctor stores.
pub fn pystr(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

/// serde_json formatter that prints exactly like Python's `json.dumps` (ensure_ascii, its separators).
struct PyFmt {
    indent: Option<usize>,
    compact: bool,
    level: usize,
    has_value: bool,
}

impl PyFmt {
    fn nl<W: ?Sized + Write>(&self, w: &mut W) -> io::Result<()> {
        w.write_all(b"\n")?;
        for _ in 0..(self.level * self.indent.unwrap_or(0)) {
            w.write_all(b" ")?;
        }
        Ok(())
    }
    fn sep<W: ?Sized + Write>(&self, w: &mut W, first: bool) -> io::Result<()> {
        if self.indent.is_some() {
            if !first {
                w.write_all(b",")?;
            }
            self.nl(w)
        } else if first {
            Ok(())
        } else if self.compact {
            w.write_all(b",")
        } else {
            w.write_all(b", ")
        }
    }
}

impl Formatter for PyFmt {
    fn begin_array<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.level += 1;
        self.has_value = false;
        w.write_all(b"[")
    }
    fn end_array<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.level -= 1;
        if self.indent.is_some() && self.has_value {
            self.nl(w)?;
        }
        w.write_all(b"]")
    }
    fn begin_array_value<W: ?Sized + Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        self.sep(w, first)
    }
    fn end_array_value<W: ?Sized + Write>(&mut self, _w: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }
    fn begin_object<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.level += 1;
        self.has_value = false;
        w.write_all(b"{")
    }
    fn end_object<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.level -= 1;
        if self.indent.is_some() && self.has_value {
            self.nl(w)?;
        }
        w.write_all(b"}")
    }
    fn begin_object_key<W: ?Sized + Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        self.sep(w, first)
    }
    fn begin_object_value<W: ?Sized + Write>(&mut self, w: &mut W) -> io::Result<()> {
        if self.compact {
            w.write_all(b":")
        } else {
            w.write_all(b": ")
        }
    }
    fn end_object_value<W: ?Sized + Write>(&mut self, _w: &mut W) -> io::Result<()> {
        self.has_value = true;
        Ok(())
    }
    fn write_string_fragment<W: ?Sized + Write>(&mut self, w: &mut W, fragment: &str) -> io::Result<()> {
        let mut start = 0;
        for (i, c) in fragment.char_indices() {
            if (c as u32) < 0x7f {
                continue;
            }
            w.write_all(&fragment.as_bytes()[start..i])?;
            let mut units = [0u16; 2];
            for u in c.encode_utf16(&mut units) {
                write!(w, "\\u{:04x}", u)?;
            }
            start = i + c.len_utf8();
        }
        w.write_all(&fragment.as_bytes()[start..])
    }
}

fn dump(v: &Value, indent: Option<usize>, compact: bool) -> String {
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut out, PyFmt { indent, compact, level: 0, has_value: false });
    let _ = v.serialize(&mut ser);
    String::from_utf8(out).unwrap_or_default()
}

/// `json.dumps(v)`
pub fn dumps(v: &Value) -> String {
    dump(v, None, false)
}

/// `json.dumps(v, separators=(",", ":"))`
pub fn dumps_compact(v: &Value) -> String {
    dump(v, None, true)
}

/// `json.dumps(v, indent=n)`
pub fn dumps_indent(v: &Value, n: usize) -> String {
    dump(v, Some(n), false)
}

// ------------------------------------------------------------------------------------------ files

static TMP_N: AtomicU64 = AtomicU64::new(0);

pub fn unique_suffix() -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    format!("{}-{}-{}", std::process::id(), nanos, TMP_N.fetch_add(1, Ordering::Relaxed))
}

pub fn mkdir_private(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(path)
}

/// Write `text` to `path` through a temp file in the same folder: 0600, then an atomic rename.
pub fn atomic_write(path: &Path, text: &str) -> io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    mkdir_private(dir)?;
    let tmp = dir.join(format!(".tmp-{}", unique_suffix()));
    let res = (|| {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        f.write_all(text.as_bytes())?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}

/// A fresh private (0700) scratch folder under the system temp dir.
pub fn temp_dir(prefix: &str) -> io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let p = std::env::temp_dir().join(format!("{}{}", prefix, unique_suffix()));
    std::fs::DirBuilder::new().mode(0o700).create(&p)?;
    Ok(p)
}

/// A fresh private (0600) file under the system temp dir; returns its path.
pub fn temp_file(prefix: &str, suffix: &str, content: &str) -> io::Result<PathBuf> {
    use std::os::unix::fs::OpenOptionsExt;
    let p = std::env::temp_dir().join(format!("{}{}{}", prefix, unique_suffix(), suffix));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p)?;
    f.write_all(content.as_bytes())?;
    Ok(p)
}

// ------------------------------------------------------------------------------------------ processes

#[derive(Debug)]
pub enum RunErr {
    NotFound,
    Timeout,
    Other(String),
}

pub struct Ran {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

fn drain(mut r: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::Builder::new()
        .stack_size(128 * 1024)
        .spawn(move || {
            let mut b = Vec::new();
            let _ = r.read_to_end(&mut b);
            b
        })
        .expect("spawn reader")
}

/// Run a program to completion (stdin from `input`, or closed), killing it after `timeout`.
pub fn run_full(argv: &[&str], timeout: Duration, input: Option<&str>, cwd: Option<&Path>, env: &[(String, String)]) -> Result<Ran, RunErr> {
    let Some((prog, rest)) = argv.split_first() else {
        return Err(RunErr::NotFound);
    };
    let mut cmd = Command::new(prog);
    cmd.args(rest).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => RunErr::NotFound,
        _ => RunErr::Other(e.to_string()),
    })?;
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        let data = text.as_bytes().to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&data);
        });
    }
    let out = drain(child.stdout.take().expect("piped"));
    let err = drain(child.stderr.take().expect("piped"));
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out.join();
                    let _ = err.join();
                    return Err(RunErr::Timeout);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(e) => return Err(RunErr::Other(e.to_string())),
        }
    };
    use std::os::unix::process::ExitStatusExt;
    let code = status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0));
    Ok(Ran {
        code,
        stdout: String::from_utf8_lossy(&out.join().unwrap_or_default()).into_owned(),
        stderr: String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned(),
    })
}

/// The system runner: stdout of the program ("" when it cannot run or times out), even on a non-zero exit.
pub fn sys_run(argv: &[&str]) -> String {
    sys_run_t(argv, 5)
}

pub fn sys_run_t(argv: &[&str], secs: u64) -> String {
    run_full(argv, Duration::from_secs(secs), None, None, &[]).map(|r| r.stdout).unwrap_or_default()
}

/// Spawn a detached program (own session, no stdio) and reap it from a tiny thread.
pub fn spawn_detached(argv: &[String], env: &[(String, String)]) -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    let (prog, rest) = argv.split_first().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty command"))?;
    let mut cmd = Command::new(prog);
    cmd.args(rest).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    for (k, v) in env {
        cmd.env(k, v);
    }
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    std::thread::Builder::new().stack_size(64 * 1024).spawn(move || {
        let _ = child.wait();
    })?;
    Ok(())
}
