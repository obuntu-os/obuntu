//! Small shared helpers: JSON access/printing that matches Python's `json.dumps`, running programs with a
//! timeout, local-time conversions and char-aware string slicing.

use serde::Serialize;
use serde_json::ser::Formatter;
use serde_json::Value;
use std::ffi::{CStr, CString};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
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

pub(crate) type ThreadSpawner<'a> = &'a dyn Fn(&str, usize, Box<dyn FnOnce() + Send + 'static>) -> io::Result<std::thread::JoinHandle<()>>;

fn default_thread_spawner(name: &str, stack_size: usize, f: Box<dyn FnOnce() + Send + 'static>) -> io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new().name(name.into()).stack_size(stack_size).spawn(f)
}

fn set_nonblocking(fd: libc::c_int) {
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags >= 0 {
            let _ = libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }
}

struct InlineStdin {
    pipe: ChildStdin,
    data: Vec<u8>,
    pos: usize,
}

enum StdinIo {
    None,
    Threaded(std::thread::JoinHandle<()>),
    Inline(Option<InlineStdin>),
}

enum PipeIo<R> {
    None,
    Threaded(std::thread::JoinHandle<()>, Arc<Mutex<Vec<u8>>>),
    Inline(Option<R>, Vec<u8>),
}

fn try_spawn_stdin(input: Option<&str>, pipe: Option<ChildStdin>, spawner: ThreadSpawner<'_>) -> StdinIo {
    let (Some(text), Some(stdin)) = (input, pipe) else {
        return StdinIo::None;
    };
    let data = text.as_bytes().to_vec();
    if data.is_empty() {
        drop(stdin);
        return StdinIo::None;
    }
    let slot = Arc::new(Mutex::new(Some((stdin, data))));
    let slot_bg = Arc::clone(&slot);
    match spawner(
        "obuntu-doctor-in",
        64 * 1024,
        Box::new(move || {
            if let Some((mut writer, bytes)) = slot_bg.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = writer.write_all(&bytes);
            }
        }),
    ) {
        Ok(handle) => StdinIo::Threaded(handle),
        Err(_) => {
            let recovered = slot.lock().unwrap_or_else(|e| e.into_inner()).take().map(|(pipe, data)| InlineStdin { pipe, data, pos: 0 });
            StdinIo::Inline(recovered)
        }
    }
}

fn try_spawn_reader<R: Read + Send + 'static>(pipe: Option<R>, spawner: ThreadSpawner<'_>) -> PipeIo<R> {
    let Some(r) = pipe else {
        return PipeIo::None;
    };
    let slot = Arc::new(Mutex::new(Some(r)));
    let slot_bg = Arc::clone(&slot);
    let buf = Arc::new(Mutex::new(Vec::new()));
    let buf_bg = Arc::clone(&buf);
    match spawner(
        "obuntu-doctor-io",
        128 * 1024,
        Box::new(move || {
            let mut local = Vec::new();
            if let Some(mut reader) = slot_bg.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = reader.read_to_end(&mut local);
            }
            *buf_bg.lock().unwrap_or_else(|e| e.into_inner()) = local;
        }),
    ) {
        Ok(handle) => PipeIo::Threaded(handle, buf),
        Err(_) => {
            let recovered = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
            PipeIo::Inline(recovered, Vec::new())
        }
    }
}

fn drain_nonblocking<R: Read>(pipe: &mut Option<R>, buf: &mut Vec<u8>) {
    let mut tmp = [0u8; 8192];
    loop {
        let Some(r) = pipe.as_mut() else {
            return;
        };
        match r.read(&mut tmp) {
            Ok(0) => {
                *pipe = None;
                return;
            }
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
            Err(_) => {
                *pipe = None;
                return;
            }
        }
    }
}

fn push_nonblocking_stdin(slot: &mut Option<InlineStdin>) {
    loop {
        let Some(st) = slot.as_mut() else {
            return;
        };
        if st.pos >= st.data.len() {
            *slot = None;
            return;
        }
        match st.pipe.write(&st.data[st.pos..]) {
            Ok(0) => {
                *slot = None;
                return;
            }
            Ok(n) => {
                st.pos += n;
                if st.pos >= st.data.len() {
                    *slot = None;
                    return;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return,
            Err(_) => {
                *slot = None;
                return;
            }
        }
    }
}

fn poll_inline(stdin_io: &mut StdinIo, out_io: &mut PipeIo<ChildStdout>, err_io: &mut PipeIo<ChildStderr>, wait_ms: i32) -> bool {
    let mut fds = [
        libc::pollfd { fd: -1, events: 0, revents: 0 },
        libc::pollfd { fd: -1, events: 0, revents: 0 },
        libc::pollfd { fd: -1, events: 0, revents: 0 },
    ];
    let mut count = 0usize;
    let mut idx_in = None;
    let mut idx_out = None;
    let mut idx_err = None;

    if let StdinIo::Inline(Some(ref s)) = stdin_io {
        idx_in = Some(count);
        fds[count] = libc::pollfd { fd: s.pipe.as_raw_fd(), events: libc::POLLOUT, revents: 0 };
        count += 1;
    }
    if let PipeIo::Inline(Some(ref r), _) = out_io {
        idx_out = Some(count);
        fds[count] = libc::pollfd { fd: r.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        count += 1;
    }
    if let PipeIo::Inline(Some(ref r), _) = err_io {
        idx_err = Some(count);
        fds[count] = libc::pollfd { fd: r.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        count += 1;
    }
    if count == 0 {
        return false;
    }
    let rc = unsafe { libc::poll(fds.as_mut_ptr(), count as libc::nfds_t, wait_ms) };
    if rc > 0 {
        if let Some(i) = idx_in {
            if fds[i].revents & (libc::POLLOUT | libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                if let StdinIo::Inline(ref mut s) = stdin_io {
                    push_nonblocking_stdin(s);
                }
            }
        }
        if let Some(i) = idx_out {
            if fds[i].revents & (libc::POLLIN | libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                if let PipeIo::Inline(ref mut r, ref mut buf) = out_io {
                    drain_nonblocking(r, buf);
                }
            }
        }
        if let Some(i) = idx_err {
            if fds[i].revents & (libc::POLLIN | libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
                if let PipeIo::Inline(ref mut r, ref mut buf) = err_io {
                    drain_nonblocking(r, buf);
                }
            }
        }
    }
    true
}

fn join_all(stdin_io: StdinIo, out_io: PipeIo<ChildStdout>, err_io: PipeIo<ChildStderr>) -> (Vec<u8>, Vec<u8>) {
    match stdin_io {
        StdinIo::Threaded(h) => {
            let _ = h.join();
        }
        StdinIo::Inline(s) => drop(s),
        StdinIo::None => {}
    }
    let stdout = match out_io {
        PipeIo::Threaded(h, buf) => {
            let _ = h.join();
            std::mem::take(&mut *buf.lock().unwrap_or_else(|e| e.into_inner()))
        }
        PipeIo::Inline(mut r, mut buf) => {
            drain_nonblocking(&mut r, &mut buf);
            buf
        }
        PipeIo::None => Vec::new(),
    };
    let stderr = match err_io {
        PipeIo::Threaded(h, buf) => {
            let _ = h.join();
            std::mem::take(&mut *buf.lock().unwrap_or_else(|e| e.into_inner()))
        }
        PipeIo::Inline(mut r, mut buf) => {
            drain_nonblocking(&mut r, &mut buf);
            buf
        }
        PipeIo::None => Vec::new(),
    };
    (stdout, stderr)
}

/// Run a program to completion (stdin from `input`, or closed), killing it after `timeout`.
pub fn run_full(argv: &[&str], timeout: Duration, input: Option<&str>, cwd: Option<&Path>, env: &[(String, String)]) -> Result<Ran, RunErr> {
    run_full_with_spawner(argv, timeout, input, cwd, env, &default_thread_spawner)
}

pub(crate) fn run_full_with_spawner(
    argv: &[&str],
    timeout: Duration,
    input: Option<&str>,
    cwd: Option<&Path>,
    env: &[(String, String)],
    spawner: ThreadSpawner<'_>,
) -> Result<Ran, RunErr> {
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
    let mut stdin_io = try_spawn_stdin(input, child.stdin.take(), spawner);
    let mut out_io = try_spawn_reader(child.stdout.take(), spawner);
    let mut err_io = try_spawn_reader(child.stderr.take(), spawner);
    if let StdinIo::Inline(Some(ref s)) = stdin_io {
        set_nonblocking(s.pipe.as_raw_fd());
    }
    if let PipeIo::Inline(Some(ref r), _) = out_io {
        set_nonblocking(r.as_raw_fd());
    }
    if let PipeIo::Inline(Some(ref r), _) = err_io {
        set_nonblocking(r.as_raw_fd());
    }
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                let elapsed = start.elapsed();
                if elapsed >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = join_all(stdin_io, out_io, err_io);
                    return Err(RunErr::Timeout);
                }
                let rem_ms = timeout.saturating_sub(elapsed).as_millis().min(5) as i32;
                let wait_ms = rem_ms.max(1);
                if !poll_inline(&mut stdin_io, &mut out_io, &mut err_io, wait_ms) {
                    std::thread::sleep(Duration::from_millis(wait_ms.min(2) as u64));
                }
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = join_all(stdin_io, out_io, err_io);
                return Err(RunErr::Other(e.to_string()));
            }
        }
    };
    let (stdout, stderr) = join_all(stdin_io, out_io, err_io);
    use std::os::unix::process::ExitStatusExt;
    let code = status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0));
    Ok(Ran {
        code,
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    })
}

/// The system runner: stdout of the program ("" when it cannot run or times out), even on a non-zero exit.
pub fn sys_run(argv: &[&str]) -> String {
    sys_run_t(argv, 5)
}

pub fn sys_run_t(argv: &[&str], secs: u64) -> String {
    run_full(argv, Duration::from_secs(secs), None, None, &[]).map(|r| r.stdout).unwrap_or_default()
}

struct DetachedReaper {
    children: Mutex<Vec<Child>>,
    cv: Condvar,
    started: AtomicBool,
}

fn detached_reaper() -> &'static DetachedReaper {
    static REAPER: OnceLock<DetachedReaper> = OnceLock::new();
    REAPER.get_or_init(|| DetachedReaper {
        children: Mutex::new(Vec::new()),
        cv: Condvar::new(),
        started: AtomicBool::new(false),
    })
}

fn ensure_reaper_thread(reaper: &'static DetachedReaper) {
    if reaper.started.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new().name("obuntu-doctor-reaper".into()).stack_size(64 * 1024).spawn(move || {
        let mut list = reaper.children.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            list.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
            if list.is_empty() {
                list = reaper.cv.wait(list).unwrap_or_else(|e| e.into_inner());
            } else {
                let (guard, _) = reaper.cv.wait_timeout(list, Duration::from_millis(250)).unwrap_or_else(|e| e.into_inner());
                list = guard;
            }
        }
    });
    if spawned.is_err() {
        reaper.started.store(false, Ordering::Release);
    }
}

/// Spawn a detached program (own session, no stdio) and reap it from a single shared background thread.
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
    let child = cmd.spawn()?;
    let reaper = detached_reaper();
    {
        let mut list = reaper.children.lock().unwrap_or_else(|e| e.into_inner());
        list.retain_mut(|c| matches!(c.try_wait(), Ok(None)));
        list.push(child);
    }
    ensure_reaper_thread(reaper);
    reaper.cv.notify_one();
    Ok(())
}
