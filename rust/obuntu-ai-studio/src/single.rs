//! Single instance: the first launch listens on
//! `$XDG_RUNTIME_DIR/obuntu-ai-studio.sock`; later launches send their
//! request there ("focus" or "thread <id>") and exit.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Focus,
    Thread(String),
}

impl Request {
    pub fn encode(&self) -> String {
        match self {
            Request::Focus => "focus\n".into(),
            Request::Thread(id) => format!("thread {}\n", id.replace('\n', " ")),
        }
    }
    pub fn decode(line: &str) -> Option<Request> {
        let l = line.trim();
        if l == "focus" {
            Some(Request::Focus)
        } else {
            l.strip_prefix("thread ").map(|id| Request::Thread(id.trim().to_string())).filter(|r| r != &Request::Thread(String::new()))
        }
    }
}

pub fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join(format!("obuntu-ai-studio-{}", unsafe_uid())));
    dir.join("obuntu-ai-studio.sock")
}

fn unsafe_uid() -> String {
    // No libc dependency: the owner of /proc/self is us.
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("Uid:")).and_then(|l| l.split_whitespace().nth(1)).map(str::to_string))
        .unwrap_or_else(|| "user".into())
}

/// Try to hand the request to a running instance. True if one took it.
pub fn forward(req: &Request) -> bool {
    let path = socket_path();
    let Ok(mut s) = UnixStream::connect(&path) else { return false };
    let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    if s.write_all(req.encode().as_bytes()).is_err() {
        return false;
    }
    let mut ack = String::new();
    BufReader::new(s).read_line(&mut ack).is_ok() && ack.trim() == "ok"
}

/// Become the instance: bind the socket (replacing a stale one) and call
/// `on_request` for each request, from a background thread.
pub fn listen(on_request: impl Fn(Request) + Send + 'static) -> std::io::Result<()> {
    let path = socket_path();
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(_) => {
            // Someone answered a moment ago? Then they own it. Else it's stale.
            if UnixStream::connect(&path).is_ok() {
                return Err(std::io::Error::new(std::io::ErrorKind::AddrInUse, "already running"));
            }
            let _ = std::fs::remove_file(&path);
            UnixListener::bind(&path)?
        }
    };
    std::thread::Builder::new().name("single-instance".into()).spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut c) = conn else { continue };
            let _ = c.set_read_timeout(Some(Duration::from_secs(2)));
            let mut line = String::new();
            if BufReader::new(&c).read_line(&mut line).is_ok() {
                if let Some(req) = Request::decode(&line) {
                    let _ = c.write_all(b"ok\n");
                    on_request(req);
                }
            }
        }
    })?;
    Ok(())
}

pub fn cleanup() {
    let _ = std::fs::remove_file(socket_path());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn codec() {
        assert_eq!(Request::decode("focus\n"), Some(Request::Focus));
        assert_eq!(Request::decode("thread th-1\n"), Some(Request::Thread("th-1".into())));
        assert_eq!(Request::decode("thread \n"), None);
        assert_eq!(Request::decode("rm -rf"), None);
        assert_eq!(Request::decode(&Request::Thread("a\nb".into()).encode()), Some(Request::Thread("a b".into())));
    }
}
