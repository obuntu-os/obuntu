//! The Doctor service: one `journalctl --follow` that wakes only for coredumps and unit failures (blocked on a pipe
//! otherwise: no polling, no timers, near-zero idle CPU).

use serde_json::Value;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use crate::events::{self, Dispatch, Env, Notifier};
use crate::store::Store;
use crate::util::Runner;

/// Units already failed when the service starts (once, at startup).
pub fn failed_units(run: Runner) -> Vec<HashMap<String, String>> {
    let mut out = vec![];
    for scope in ["user", "system"] {
        let mut argv = vec!["systemctl"];
        if scope == "user" {
            argv.push("--user");
        }
        argv.extend(["--failed", "--no-legend", "--plain", "--no-pager"]);
        for ln in run(&argv).lines() {
            let Some(first) = ln.split_whitespace().next() else { continue };
            if first.ends_with(".service") {
                let mut e = HashMap::new();
                e.insert("MESSAGE_ID".to_string(), events::MSG_UNIT_FAILURE.to_string());
                e.insert("UNIT_RESULT".to_string(), String::new());
                e.insert("MESSAGE".to_string(), format!("{first}: failed (found at startup)"));
                e.insert(if scope == "user" { "USER_UNIT" } else { "UNIT" }.to_string(), first.to_string());
                if scope == "user" {
                    e.insert("_UID".to_string(), unsafe { libc::getuid() }.to_string());
                }
                out.push(e);
            }
        }
    }
    out
}

/// Parse one journal line: a flat map of its string fields (plus journalctl's UTF-8/byte-array encoding for
/// fields like MESSAGE/COREDUMP_CMDLINE that contain control or non-UTF-8 bytes; non-byte arrays are dropped).
fn parse_entry(ln: &str) -> Option<HashMap<String, String>> {
    let Ok(Value::Object(m)) = serde_json::from_str::<Value>(ln) else { return None };
    Some(
        m.into_iter()
            .filter_map(|(k, v)| match v {
                Value::String(s) => Some((k, s)),
                Value::Array(arr) if !arr.is_empty() => {
                    let bytes: Option<Vec<u8>> = arr.iter().map(|x| x.as_u64().and_then(|n| u8::try_from(n).ok())).collect();
                    bytes.map(|b| {
                        let s = String::from_utf8_lossy(&b);
                        let cleaned = if k == "COREDUMP_CMDLINE" { s.replace('\0', " ") } else { s.into_owned() };
                        (k, cleaned)
                    })
                }
                _ => None,
            })
            .collect(),
    )
}

pub fn handle_entries(entries: impl Iterator<Item = HashMap<String, String>>, store: &Store, notifier: &Notifier, env: &Env, dispatch: Dispatch) -> usize {
    let mut n = 0;
    for entry in entries {
        if events::ingest(events::event_from_journal(&entry, env), store, Some(notifier), dispatch).is_some() {
            n += 1;
        }
    }
    n
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn handle_lines(lines: impl Iterator<Item = String>, store: &Store, notifier: &Notifier, env: &Env, dispatch: Dispatch) -> usize {
    handle_entries(lines.filter_map(|l| parse_entry(&l)), store, notifier, env, dispatch)
}

static CHILD: AtomicI32 = AtomicI32::new(0);
static STOPPING: AtomicBool = AtomicBool::new(false);

extern "C" fn on_term(_sig: libc::c_int) {
    STOPPING.store(true, Ordering::SeqCst);
    let pid = CHILD.load(Ordering::SeqCst);
    if pid > 0 {
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
}

/// Run the watcher. `argv` replaces the journalctl command (tests). Returns the exit code.
pub fn serve(store: &Store, argv: Option<Vec<String>>, catchup: bool, notifier: &Notifier, env: &Env, dispatch: Dispatch) -> i32 {
    if catchup {
        let entries = failed_units(env.run);
        handle_entries(entries.into_iter(), store, notifier, env, dispatch);
        crate::redact::release();
    }
    let cmd: Vec<String> = argv.unwrap_or_else(|| {
        let mut c: Vec<String> = ["journalctl", "--follow", "--lines=0", "--output=json", "--no-pager"].iter().map(|s| s.to_string()).collect();
        c.extend(events::journal_match());
        c
    });
    let mut child = match Command::new(&cmd[0]).args(&cmd[1..]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("obuntu-doctor: cannot start {}: {e}", cmd[0]);
            return 1;
        }
    };
    CHILD.store(child.id() as i32, Ordering::SeqCst);
    STOPPING.store(false, Ordering::SeqCst);
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_term as extern "C" fn(libc::c_int) as usize;
        libc::sigemptyset(&mut sa.sa_mask);
        libc::sigaction(libc::SIGTERM, &sa, std::ptr::null_mut());
    }
    let stdout = child.stdout.take().expect("piped");
    let mut reader = BufReader::with_capacity(16 * 1024, stdout);
    let mut buf: Vec<u8> = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf);
                if let Some(entry) = parse_entry(line.trim_end()) {
                    // one odd entry must never stop the service
                    handle_entries(std::iter::once(entry), store, notifier, env, dispatch);
                    // back to the idle footprint until the next problem
                    crate::redact::release();
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(1);
    CHILD.store(0, Ordering::SeqCst);
    if STOPPING.load(Ordering::SeqCst) {
        0
    } else if code == 0 {
        1 // journalctl ending by itself is a failure: systemd restarts the service
    } else {
        code
    }
}
