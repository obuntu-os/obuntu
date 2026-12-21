//! Spawns the backend commands of the threads contract and turns their
//! output into typed results. Blocking (std::process); callers run these off
//! the UI thread.
//!
//! `OBUNTU_AI_BIN` / `OBUNTU_AI_USAGE_BIN` / `OBUNTU_AI_ACCOUNTS_BIN` override the command paths (the
//! dev mock backend uses this).

use std::io::Write;
use std::process::{Child, Command, Stdio};

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::model::*;

#[derive(Debug, Clone, PartialEq)]
pub enum BackendError {
    /// The command isn't installed (or not executable).
    NotInstalled(String),
    /// Ran and failed: the backend's own `{"error": ...}` text, or a summary.
    Failed(String),
    /// Ran but printed something that isn't the expected JSON.
    BadOutput(String),
}

impl std::fmt::Display for BackendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BackendError::NotInstalled(cmd) => write!(
                f,
                "The Obuntu AI backend ({cmd}) isn't installed. Add AI tools in Setup > Apps, or install the obuntu-ai package."
            ),
            BackendError::Failed(m) => write!(f, "{m}"),
            BackendError::BadOutput(m) => write!(f, "The AI backend sent something unexpected: {m}"),
        }
    }
}

impl std::error::Error for BackendError {}

pub type Result<T> = std::result::Result<T, BackendError>;

#[derive(Debug, Clone)]
pub struct Backend {
    pub ai_bin: String,
    pub usage_bin: String,
    pub accounts_bin: String,
}

impl Default for Backend {
    fn default() -> Self {
        Backend::from_env()
    }
}

/// Pull `{"error": "..."}` out of output, else the last non-empty line.
pub fn error_text(stdout: &str, stderr: &str) -> String {
    for s in [stdout, stderr] {
        if let Ok(v) = serde_json::from_str::<Value>(s.trim()) {
            if let Some(e) = v.get("error").and_then(Value::as_str) {
                return e.to_string();
            }
        }
    }
    let tail = stderr.lines().chain(stdout.lines()).filter(|l| !l.trim().is_empty()).last();
    tail.map(|l| l.trim().chars().take(300).collect()).unwrap_or_else(|| "The AI backend failed without saying why.".into())
}

/// Parse a command's stdout as T; `{"error": ...}` on stdout is a failure even with exit 0.
pub fn parse_output<T: DeserializeOwned>(stdout: &str) -> Result<T> {
    let v: Value = serde_json::from_str(stdout.trim())
        .map_err(|e| BackendError::BadOutput(format!("{e} in {:?}", stdout.chars().take(120).collect::<String>())))?;
    if let Some(e) = v.as_object().and_then(|o| o.get("error")).and_then(Value::as_str) {
        return Err(BackendError::Failed(e.to_string()));
    }
    serde_json::from_value(v).map_err(|e| BackendError::BadOutput(e.to_string()))
}

impl Backend {
    pub fn from_env() -> Self {
        Backend {
            ai_bin: std::env::var("OBUNTU_AI_BIN").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "obuntu-ai".into()),
            usage_bin: std::env::var("OBUNTU_AI_USAGE_BIN")
                .ok()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "obuntu-ai-usage".into()),
            accounts_bin: std::env::var("OBUNTU_AI_ACCOUNTS_BIN")
                .ok()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "obuntu-ai-accounts".into()),
        }
    }

    fn run_raw(&self, bin: &str, args: &[String], stdin: Option<&str>) -> Result<String> {
        let mut cmd = Command::new(bin);
        cmd.args(args)
            .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("OBUNTU_AI_CLIENT", "obuntu-ai-studio");
        let mut child = cmd.spawn().map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied => {
                BackendError::NotInstalled(bin.to_string())
            }
            _ => BackendError::Failed(format!("could not start {bin}: {e}")),
        })?;
        if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
            let _ = pipe.write_all(text.as_bytes());
        }
        let out = child.wait_with_output().map_err(|e| BackendError::Failed(format!("{bin}: {e}")))?;
        let so = String::from_utf8_lossy(&out.stdout).into_owned();
        if !out.status.success() {
            let se = String::from_utf8_lossy(&out.stderr);
            return Err(BackendError::Failed(error_text(&so, &se)));
        }
        Ok(so)
    }

    fn ai<T: DeserializeOwned>(&self, args: &[String], stdin: Option<&str>) -> Result<T> {
        parse_output(&self.run_raw(&self.ai_bin, args, stdin)?)
    }

    /// Commands whose result is just `{ok}`; non-JSON success output is accepted.
    fn ai_ok(&self, args: &[String]) -> Result<()> {
        let out = self.run_raw(&self.ai_bin, args, None)?;
        if out.trim().is_empty() {
            return Ok(());
        }
        match serde_json::from_str::<Value>(out.trim()) {
            Ok(v) => match v.get("error").and_then(Value::as_str) {
                Some(e) => Err(BackendError::Failed(e.to_string())),
                None => Ok(()),
            },
            Err(_) => Ok(()),
        }
    }

    pub fn list_threads(&self) -> Result<Vec<ThreadSummary>> {
        self.ai(&s(&["threads", "list", "--json"]), None)
    }
    pub fn show_thread(&self, id: &str) -> Result<Thread> {
        self.ai(&s(&["threads", "show", id, "--json"]), None)
    }
    /// The prompt always goes on stdin (`--prompt -`), never argv.
    pub fn new_thread(&self, project: &str, prompt: &str, route: &Route, sandbox: bool) -> Result<NewThread> {
        let mut a = s(&["threads", "new", "--project", project, "--prompt", "-"]);
        a.extend(route.flags(true));
        a.push(if sandbox { "--sandbox" } else { "--direct" }.into());
        a.push("--json".into());
        self.ai(&a, Some(prompt))
    }
    pub fn send(&self, id: &str, prompt: &str) -> Result<()> {
        let _: Value = self.ai(&s(&["threads", "send", id, "--prompt", "-", "--json"]), Some(prompt))?;
        Ok(())
    }
    pub fn switch(&self, id: &str, route: &Route) -> Result<()> {
        let mut a = s(&["threads", "switch", id]);
        a.extend(route.flags(false));
        a.push("--json".into());
        self.ai_ok(&a)
    }
    pub fn pin(&self, id: &str, route: &Route) -> Result<()> {
        let mut a = s(&["threads", "pin", id]);
        a.extend(route.flags(false));
        self.ai_ok(&a)
    }
    pub fn unpin(&self, id: &str) -> Result<()> {
        self.ai_ok(&s(&["threads", "pin", id, "--unpin"]))
    }
    /// stop / apply / discard / delete.
    pub fn simple(&self, verb: &str, id: &str) -> Result<()> {
        self.ai_ok(&s(&["threads", verb, id]))
    }
    pub fn diff(&self, id: &str) -> Result<Diff> {
        self.ai(&s(&["threads", "diff", id, "--json"]), None)
    }
    /// Start a sub-thread of `parent`; `size` is auto|local|small|medium|large.
    pub fn delegate(&self, parent: &str, prompt: &str, size: &str) -> Result<NewThread> {
        let mut a = s(&["threads", "delegate", parent, "--prompt", "-"]);
        if !size.is_empty() {
            a.extend(s(&["--tier", size]));
        }
        a.push("--json".into());
        self.ai(&a, Some(prompt))
    }
    /// `queue` (after the current run ends) or `steer` (interrupt now).
    pub fn queue_or_steer(&self, verb: &str, id: &str, prompt: &str) -> Result<()> {
        let _: Value = self.ai(&s(&["threads", verb, id, "--prompt", "-", "--json"]), Some(prompt))?;
        Ok(())
    }
    /// cancel (with sub-threads) / retry (one model size up) / archive / unarchive / settle.
    pub fn orchestrate(&self, verb: &str, id: &str) -> Result<()> {
        self.ai_ok(&s(&["threads", verb, id, "--json"]))
    }
    pub fn set_group(&self, id: &str, name: &str) -> Result<()> {
        self.ai_ok(&s(&["threads", "group", id, name, "--json"]))
    }
    /// What a tool has that can be imported (read-only listing).
    pub fn import_list(&self, source: &str) -> Result<ImportList> {
        self.ai(&s(&["threads", "import", "--from", source, "--list", "--limit", "100"]), None)
    }
    pub fn import_sessions(&self, source: &str, ids: &[String]) -> Result<ImportResult> {
        let mut a = s(&["threads", "import", "--from", source]);
        for i in ids {
            a.extend(s(&["--id", i]));
        }
        self.ai(&a, None)
    }
    pub fn accounts(&self) -> Result<Vec<Account>> {
        self.ai(&s(&["accounts", "--json"]), None)
    }
    /// Provider/account choices with readiness and remaining allowance.
    pub fn providers(&self) -> Result<Vec<ProviderChoice>> {
        self.ai(&s(&["threads", "providers", "--json"]), None)
    }
    pub fn usage_raw(&self) -> Result<Value> {
        parse_output(&self.run_raw(&self.usage_bin, &s(&["--json", "--paid"]), None)?)
    }

    /// Add another account for a provider and sign in to it. The sign-in runs
    /// in the top-bar panel (obuntu-ai-signin), never in a terminal.
    pub fn add_account(&self, provider: &str) -> Result<()> {
        self.run_raw(&self.accounts_bin, &s(&["add", provider, "--signin", "--json"]), None).map(|_| ())
    }
    /// Sign in to an existing account (panel flow, no terminal).
    pub fn signin_account(&self, id: &str) -> Result<()> {
        self.run_raw(&self.accounts_bin, &s(&["signin", id]), None).map(|_| ())
    }

    /// Start `threads watch --jsonl`; the caller reads stdout with
    /// [`crate::stream::WatchReader`] and kills the child when done.
    pub fn watch(&self) -> Result<Child> {
        let mut cmd = Command::new(&self.ai_bin);
        // The watcher polls; it must never outlive the window (crash, kill -9,
        // quit without drop). Linux sends it SIGTERM when we go away.
        #[cfg(target_os = "linux")]
        unsafe {
            use std::os::unix::process::CommandExt;
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong, 0, 0, 0);
                Ok(())
            });
        }
        cmd.args(["threads", "watch", "--jsonl"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env("OBUNTU_AI_CLIENT", "obuntu-ai-studio")
            .spawn()
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied => {
                    BackendError::NotInstalled(self.ai_bin.clone())
                }
                _ => BackendError::Failed(format!("could not start the live view: {e}")),
            })
    }
}

fn s(a: &[&str]) -> Vec<String> {
    a.iter().map(|x| x.to_string()).collect()
}
