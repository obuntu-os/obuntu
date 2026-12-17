//! Redaction for everything Doctor stores or shows: the Ask-AI redactor (keys, e-mails, addresses, tokens,
//! Wi-Fi/VPN names, home folder, the owner's names) plus ids that identify one machine. Exact parity with
//! `redact.py` + `ai/explain.py::redact` + `ai/providers.py::redact_text`. Applied BEFORE anything is written to
//! the history, so the history on disk is already safe to read aloud.

use fancy_regex::{Regex, RegexBuilder};
use std::sync::{Arc, Mutex, OnceLock};

use crate::util::{clen, head, splitlines, tail};

const CAP_LINE: usize = 300;

fn rx(p: &str) -> Regex {
    // small lazy-DFA caches: the service keeps these only while it handles one event (see `release`)
    RegexBuilder::new(p).backtrack_limit(20_000_000).delegate_dfa_size_limit(256 * 1024).build().unwrap_or_else(|e| panic!("bad redaction pattern {p}: {e}"))
}

struct Rules {
    /// providers.redact_text
    base: Vec<(Regex, &'static str)>,
    /// explain._RX
    more: Vec<(Regex, &'static str)>,
    /// redact._EXTRA
    extra: Vec<(Regex, &'static str)>,
}

fn build_rules() -> Rules {
    Rules {
        base: vec![
            (rx(r"-----BEGIN [A-Z ]+ PRIVATE KEY-----[\s\S]*?-----END [A-Z ]+ PRIVATE KEY-----"), "<REDACTED_PRIVATE_KEY>"),
            (rx(r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9_]{20,}\b"), "<REDACTED_GH_TOKEN>"),
            (rx(r"\b(?:sk-ant-|sk-proj-|sk-or-|sk-)[A-Za-z0-9_-]{16,}\b"), "<REDACTED_API_KEY>"),
            (rx(r"\bAIza[0-9A-Za-z_-]{30,}\b"), "<REDACTED_GOOGLE_KEY>"),
            (rx(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"), "<REDACTED_AWS_KEY>"),
            (rx(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b"), "<REDACTED_EMAIL>"),
            (rx(r"\b(?:[0-9]{1,3}\.){3}[0-9]{1,3}\b"), "<REDACTED_IP>"),
            (rx(r#"(?i)\b(password|passwd|secret|token|api[_-]?key|bearer)\s*[:=]\s*['"]?[^\s'"]{6,}"#), "${1}=<REDACTED>"),
        ],
        more: vec![
            (rx(r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|$)"), "<private key>"),
            (rx(r"\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}\b"), "<token>"),
            (rx(r"(?i)\b(authorization|cookie|set-cookie|x-api-key)\s*[:=]\s*[^\r\n]+"), "${1}: <hidden>"),
            (rx(r"(?i)\b(bearer|basic)\s+[A-Za-z0-9._~+/=-]{8,}"), "${1} <hidden>"),
            (rx(r#"(?i)([?&;](?:access_?token|token|key|apikey|api_key|auth|sig|signature|password|pass|secret)=)[^&\s"']+"#), "${1}<hidden>"),
            (rx(r"(?i)(\b[a-z][a-z0-9+.-]*://)[^/\s:@]+:[^/\s@]+@"), "${1}<user>@"),
            (rx(r#"(?i)\b(password|passwd|passphrase|secret|token|api[_-]?key|psk|pin)\b(\s*[:=]\s*|\s+is\s+)['"]?[^\s'"]{3,}"#), "${1}${2}<hidden>"),
            (rx(r"\b[0-9A-Fa-f]{2}(?::[0-9A-Fa-f]{2}){5}\b"), "<mac>"),
            // IPv6: the "::" forms and the full 8-group form (never "10:00:35" clock times)
            (rx(r"(?<![\w:])(?=(?:[:0-9A-Fa-f]*[0-9A-Fa-f]){3})(?:[0-9A-Fa-f]{0,4}:){1,7}:[0-9A-Fa-f]{0,4}(?::[0-9A-Fa-f]{1,4}){0,6}(?![\w:])"), "<ip>"),
            (rx(r"(?<![\w:])(?:[0-9A-Fa-f]{1,4}:){7}[0-9A-Fa-f]{1,4}(?![\w:])"), "<ip>"),
            (rx(r"\b[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)*\.(?:ts\.net|local|lan|home\.arpa|internal|corp|intranet)\b"), "<host>"),
            // a name quoted after Wi-Fi / VPN words
            (rx(r#"(?i)\b(ssid|essid|wi-?fi|wlan|vpn|connection|network|hotspot|tailnet)(\s*(?:name|profile)?\s*[:=]?\s*)(['"“‘])[^'"”’\r\n]{1,64}(['"”’])"#), "${1}${2}${3}<network>${4}"),
            (rx(r#"(?i)\b(ssid|essid)\s*[:=]\s*[^\s,;'"]+"#), "${1}=<network>"),
            // long unbroken secrets: hex/base64/base58-ish runs
            (rx(r"(?<![\w/.-])(?=[A-Za-z0-9_+/=-]*\d)(?=[A-Za-z0-9_+/=-]*[A-Za-z])[A-Za-z0-9_+/=-]{40,}(?![\w/.-])"), "<token>"),
            (rx(r"\b[0-9a-fA-F]{32,}\b"), "<token>"),
            // any user's home folder -> ~
            (rx(r#"/home/[^/\s:"']+"#), "~"),
            (rx(r"/root\b"), "~"),
            (rx(r"/run/user/\d+"), "/run/user/<uid>"),
        ],
        extra: vec![
            (rx(r"\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b"), "<uuid>"),
            (rx(r"(?i)\b(machine-?id|boot_?id|serial(?: number)?)\s*[:=]\s*[0-9A-Za-z-]{8,}"), "${1}=<id>"),
            (rx(r"(?i)(\bUSER|LOGNAME|HOSTNAME)=\S+"), "${1}=<name>"),
        ],
    }
}

/// `re.sub(pattern, repl, text)`. If the matcher ever gives up (backtracking limit) the unprocessed rest is hidden:
/// redaction fails closed.
fn sub(re: &Regex, text: &str, repl: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for caps in re.captures_iter(text) {
        match caps {
            Ok(c) => {
                let m = c.get(0).expect("group 0");
                out.push_str(&text[last..m.start()]);
                c.expand(repl, &mut out);
                last = m.end();
            }
            Err(_) => {
                out.push_str("<hidden>");
                return out;
            }
        }
    }
    out.push_str(&text[last..]);
    out
}

fn apply(rules: &[(Regex, &'static str)], text: String) -> String {
    rules.iter().fold(text, |t, (re, repl)| sub(re, &t, repl))
}

/// Words that identify this person or their computer, longest first (see `explain.private_names`).
pub fn private_names(extra: &[String], nm_names: &dyn Fn() -> Vec<String>) -> Vec<String> {
    let mut names: Vec<String> = extra.to_vec();
    let mut buf = [0 as libc::c_char; 256];
    if unsafe { libc::gethostname(buf.as_mut_ptr(), buf.len() - 1) } == 0 {
        names.push(unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) }.to_string_lossy().into_owned());
    }
    if let Ok(h) = std::fs::read_to_string("/etc/hostname") {
        names.push(h.trim().to_string());
    }
    let mut pbuf = vec![0 as libc::c_char; 4096];
    let mut pw: libc::passwd = unsafe { std::mem::zeroed() };
    let mut res: *mut libc::passwd = std::ptr::null_mut();
    if unsafe { libc::getpwuid_r(libc::getuid(), &mut pw, pbuf.as_mut_ptr(), pbuf.len(), &mut res) } == 0 && !res.is_null() {
        let cs = |p: *const libc::c_char| if p.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(p) }.to_string_lossy().into_owned() };
        names.push(cs(pw.pw_name));
        let gecos = cs(pw.pw_gecos);
        let first = gecos.split(',').next().unwrap_or("").trim().to_string();
        names.push(first);
        names.extend(gecos.split_whitespace().map(|s| s.to_string()));
    }
    for v in ["USER", "LOGNAME"] {
        names.push(std::env::var(v).unwrap_or_default());
    }
    names.extend(nm_names());
    let mut out: Vec<String> = Vec::new();
    for n in names {
        let n = n.trim().to_string();
        let low = n.to_lowercase();
        if clen(&n) >= 3 && !["root", "localhost", "ubuntu", "obuntu", "user", "admin", "nobody"].contains(&low.as_str()) && !out.contains(&n) {
            out.push(n);
        }
    }
    out.sort_by_key(|n| std::cmp::Reverse(clen(n)));
    out
}

#[cfg_attr(test, allow(dead_code))]
fn nm_names() -> Vec<String> {
    use std::time::Duration;
    let Ok(r) = crate::util::run_full(&["nmcli", "-t", "-f", "NAME", "connection", "show"], Duration::from_secs(3), None, None, &[]) else {
        return vec![];
    };
    if r.code != 0 {
        return vec![];
    }
    r.stdout
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with("lo") && !l.starts_with("docker") && !l.starts_with("virbr"))
        .map(|l| l.replace("\\:", ":").trim().to_string())
        .collect()
}

struct NameRx {
    list: Vec<Regex>,
}

fn build_names(names: &[String]) -> NameRx {
    NameRx { list: names.iter().map(|n| rx(&format!(r"(?i)(?<![A-Za-z0-9]){}(?![A-Za-z0-9])", fancy_regex::escape(n)))).collect() }
}

#[cfg(not(test))]
fn private_name_list() -> &'static Vec<String> {
    static N: OnceLock<Vec<String>> = OnceLock::new();
    N.get_or_init(|| private_names(&[], &nm_names))
}

/// Tests use fixed made-up names instead of the real user / host.
#[cfg(test)]
fn private_name_list() -> &'static Vec<String> {
    static N: OnceLock<Vec<String>> = OnceLock::new();
    N.get_or_init(|| vec!["Zyxqa Person".to_string(), "zyxqa-user".to_string(), "zyxqa-box".to_string()])
}

struct Compiled {
    rules: Rules,
    names: NameRx,
}

static COMPILED: Mutex<Option<Arc<Compiled>>> = Mutex::new(None);

fn compiled() -> Arc<Compiled> {
    let mut g = COMPILED.lock().unwrap_or_else(|e| e.into_inner());
    g.get_or_insert_with(|| Arc::new(Compiled { rules: build_rules(), names: build_names(private_name_list()) })).clone()
}

/// Drop the compiled patterns (about 9 MB) and hand the memory back to the system. The service calls this after
/// every event so that it sits at ~4 MB between the (rare) problems; the next event just compiles them again.
pub fn release() {
    *COMPILED.lock().unwrap_or_else(|e| e.into_inner()) = None;
    unsafe { libc::malloc_trim(0) };
}

/// Shared redactor first, then the extra patterns, then the personal names, then the machine ids.
pub fn redact(text: &str) -> String {
    let c = compiled();
    let mut out = apply(&c.rules.base, text.to_string());
    out = apply(&c.rules.more, out);
    for re in &c.names.list {
        out = sub(re, &out, "<name>");
    }
    apply(&c.rules.extra, out)
}

/// Redact with an explicit list of names (what `redact(text, extra_names)` does in Python).
#[cfg(test)]
pub fn redact_with(text: &str, nm: &[String]) -> String {
    let c = compiled();
    let mut out = apply(&c.rules.base, text.to_string());
    out = apply(&c.rules.more, out);
    for re in &build_names(nm).list {
        out = sub(re, &out, "<name>");
    }
    apply(&c.rules.extra, out)
}

/// `_cap_lines`: keep the LAST lines (the end of a log is where it failed), each at most CAP_LINE long.
pub fn cap_lines(text: &str, max_lines: usize, max_chars: usize) -> (String, bool) {
    let mut lines: Vec<String> = splitlines(text)
        .into_iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| if clen(&l) > CAP_LINE { format!("{}…", head(&l, CAP_LINE)) } else { l })
        .collect();
    let mut cut = lines.len() > max_lines;
    if lines.len() > max_lines {
        lines = lines.split_off(lines.len() - max_lines);
    }
    let mut out = lines.join("\n");
    if clen(&out) > max_chars {
        out = format!("…{}", tail(&out, max_chars));
        cut = true;
    }
    (out, cut)
}

pub fn cap(text: &str, lines: usize, chars: usize) -> String {
    cap_lines(text, lines, chars).0
}
