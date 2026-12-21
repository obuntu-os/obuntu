//! Reports: a GitHub issue (and, when a confident small patch exists, a DRAFT pull request) for problems in Obuntu's
//! own code, an upstream report text for everything else, and a developer bundle. Drafts are always shown in full;
//! nothing is sent except by `submit_*` with the owner's explicit approval, and organisation policy can switch
//! reporting off.

use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use crate::classify;
use crate::context;
use crate::diagnose::Ai;
use crate::fixes;
use crate::redact::{cap, redact};
use crate::util::{self, dumps, gf, gs, gv, head, pystr, strftime, truthy, Runner};

pub const REPO: &str = "obuntu-os/obuntu";
pub const MAX_PATCH_FILES: usize = 3;
pub const MAX_PATCH_LINES: usize = 60;
pub const PATCH_ROOTS: [&str; 2] = ["overlay/", "tests/"];
pub const FOOTER: &str = "_Prepared by Obuntu Doctor on the reporter's computer. Logs are redacted (names, addresses, tokens, home folder). The reporter read and approved this text before it was sent._";
pub const MANAGED_AI: &str = "/etc/obuntu/managed/ai.json";

/// Organisation policy can disable reporting: ai.allow_problem_reports = false in the managed policy.
pub fn reporting_allowed_from(managed: Option<&Value>) -> (bool, String) {
    if let Some(m) = managed {
        if m.get("ai").and_then(|a| a.get("allow_problem_reports")) == Some(&Value::Bool(false)) {
            let org = match gs(m, "org") {
                "" => "Your organisation",
                o => o,
            };
            return (false, format!("{org} has turned off problem reporting."));
        }
    }
    (true, String::new())
}

/// The organisation's AI settings (None when the machine isn't managed): /etc/obuntu/managed/ai.json.
pub fn load_managed(path: &Path) -> Option<Value> {
    let d: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    if d.is_object() && d.get("managed").map(truthy).unwrap_or(false) {
        Some(d)
    } else {
        None
    }
}

pub fn reporting_allowed() -> (bool, String) {
    reporting_allowed_from(load_managed(Path::new(MANAGED_AI)).as_ref())
}

pub fn text_hash(text: &str) -> String {
    let hex: String = Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    head(&hex, 16)
}

// ---------------------------------------------------------------------------- issue text

fn steps(p: &Value) -> (String, String) {
    let empty = json!({});
    let ev = p.get("evidence").filter(|v| v.is_object()).unwrap_or(&empty);
    let hint = "<!-- Reporter: add what you were doing when it happened. -->";
    let pick = |a: &str, b: &str| -> String {
        if !a.is_empty() { a.to_string() } else { b.to_string() }
    };
    match gs(p, "kind") {
        "crash" => {
            let cmd = pick(gs(ev, "command line"), &pick(gs(ev, "executable"), gs(p, "subject")));
            (
                format!("1. Start `{cmd}`.\n2. Use it as you normally would. {hint}\n3. It ends with {}.", pick(gs(ev, "signal"), "a crash")),
                "The program keeps running.".into(),
            )
        }
        "unit" => {
            let u = pick(gs(p, "unit"), gs(p, "subject"));
            let scope = if gs(ev, "scope") == "user" { "--user " } else { "" };
            (
                format!("1. Run `systemctl {scope}restart {u}` (or log in / boot, if it starts by itself).\n2. Run `systemctl {scope}status {u}`. {hint}"),
                "The service starts and stays active.".into(),
            )
        }
        "task" => (
            format!("1. In Obuntu, run: {}.\n2. Wait for it to finish. {hint}", pick(gs(ev, "task"), gs(p, "subject"))),
            "The task finishes without an error.".into(),
        ),
        _ => (format!("1. Do what shows the message \"{}\". {hint}", gs(p, "title")), "The action completes without an error message.".into()),
    }
}

/// {repo, title, body, hash}: the full issue text, redacted. The owner edits it before it goes anywhere.
pub fn draft_issue(p: &Value, diag: Option<&Value>) -> Value {
    let empty = json!({});
    let diag = diag.filter(|d| truthy(d)).or_else(|| p.get("diagnosis").filter(|d| truthy(d))).unwrap_or(&empty);
    let ev = p.get("evidence").filter(|v| v.is_object()).unwrap_or(&empty);
    let org = p.get("origin").filter(|v| v.is_object()).unwrap_or(&empty);
    let (st, expected) = steps(p);
    let comp = if gs(org, "component").is_empty() { gs(p, "subject") } else { gs(org, "component") };
    let title = head(&redact(&format!("{comp}: {}", gs(p, "title"))), 100);
    let versions = diag.get("facts").and_then(|f| f.get("versions")).filter(|v| truthy(v)).cloned().unwrap_or(json!({}));
    let vlines: Vec<String> = versions.as_object().map(|m| m.iter().map(|(k, v)| format!("- {k}: {}", pystr(v))).collect()).unwrap_or_default();
    let vtxt = if vlines.is_empty() { "- (not collected)".to_string() } else { vlines.join("\n") };
    let mut actual: Vec<String> = vec![gs(p, "title").to_string()];
    for k in ["signal", "result", "exit code", "message"] {
        if ev.get(k).map(truthy).unwrap_or(false) {
            actual.push(format!("{k}: {}", pystr(&ev[k])));
        }
    }
    let tried: Vec<String> = p
        .get("fixes_applied")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().map(|f| format!("- {}: {}", gs(f, "title"), if f.get("ok").map(truthy).unwrap_or(false) { "worked" } else { "did not work" })).collect())
        .unwrap_or_default();
    let ai = diag.get("ai").filter(|v| v.is_object()).cloned().unwrap_or(json!({}));
    let logs: Vec<String> = diag
        .get("context")
        .and_then(|c| c.as_array())
        .map(|a| {
            a.iter()
                .filter(|s| ["Backtrace (top frames)", "Recent log", "What was recorded", "Service state"].contains(&gs(s, "name")))
                .map(|s| format!("**{}**\n```\n{}\n```", gs(s, "name"), gs(s, "text")))
                .collect()
        })
        .unwrap_or_default();
    let logs = logs.join("\n\n");
    let count = p.get("count").map(pystr).unwrap_or_else(|| "1".into());
    let mut body = format!(
        "## Summary\nObuntu Doctor recorded this problem {count} time(s) (first seen {}).\nComponent: `{comp}`{}\n\n## Steps to reproduce\n{st}\n\n## Expected\n{expected}\n\n## Actual\n{}\n\n## Versions\n{vtxt}\n\n",
        strftime("%Y-%m-%d %H:%M", gf(p, "first_seen")),
        if gs(org, "package").is_empty() { String::new() } else { format!(" (package `{}`)", gs(org, "package")) },
        actual.iter().filter(|a| !a.is_empty()).map(|a| format!("- {a}")).collect::<Vec<_>>().join("\n"),
    );
    if !tried.is_empty() {
        body += &format!("## What I tried\n{}\n\n", tried.join("\n"));
    }
    if !gs(&ai, "answer").is_empty() {
        body += &format!("## Local AI analysis (unverified)\n{}\n\n", gs(&ai, "answer"));
    }
    if !logs.is_empty() {
        body += &format!("## Logs (redacted)\n{logs}\n\n");
    }
    body += FOOTER;
    body += "\n";
    let body = redact(&body);
    let hash = text_hash(&format!("{title}\n{body}"));
    json!({"repo": REPO, "title": title, "body": body, "hash": hash})
}

/// Where a third-party problem is reported: Launchpad for Ubuntu/Debian packages, the app's homepage otherwise.
pub fn upstream_target(p: &Value, run: Runner) -> Value {
    let pkg = p.get("origin").map(|o| gs(o, "package")).unwrap_or("");
    let exe = p.get("evidence").map(|e| gs(e, "executable")).unwrap_or("");
    static PK: OnceLock<Regex> = OnceLock::new();
    static MT: OnceLock<Regex> = OnceLock::new();
    if !pkg.is_empty() && PK.get_or_init(|| Regex::new(r"^[a-z0-9][a-z0-9.+-]*$").unwrap()).is_match(pkg) {
        let out = run(&["dpkg-query", "-W", "-f=${Source}\t${Homepage}\t${Maintainer}\n", pkg]);
        let raw: Vec<&str> = out.trim().split('\t').collect();
        let first = raw.first().copied().unwrap_or("");
        let src = if first.is_empty() { pkg } else { first.split(' ').next().unwrap_or("") };
        let src = if src.is_empty() { pkg } else { src };
        let home = raw.get(1).copied().unwrap_or("");
        let maint = raw.get(2).copied().unwrap_or("");
        if MT.get_or_init(|| Regex::new(r"(?i)ubuntu|debian").unwrap()).is_match(maint) || home.is_empty() {
            return json!({"where": "Launchpad (Ubuntu)", "url": format!("https://bugs.launchpad.net/ubuntu/+source/{src}/+filebug"),
                          "how": format!("Run `ubuntu-bug {pkg}` or open the link and paste this text.")});
        }
        return json!({"where": "the app's own project", "url": home, "how": "Look for an Issues / Bug tracker link there and paste this text."});
    }
    if exe.contains("/flatpak/") || exe.contains("/snap/") || exe.ends_with(".AppImage") {
        return json!({"where": "the app's own project", "url": "", "how": "Open the app's Help or About page for its bug tracker and paste this text."});
    }
    json!({"where": "the app's maker", "url": "", "how": "Check the app's website or Help menu for where to report bugs, then paste this text."})
}

pub fn draft_upstream(p: &Value, run: Runner, diag: Option<&Value>) -> Value {
    let mut d = draft_issue(p, diag);
    d["repo"] = json!("");
    let t = upstream_target(p, run);
    let body = gs(&d, "body").replace("Obuntu Doctor recorded this problem", "This problem was recorded on Ubuntu 26.04 (Obuntu)").replace("Prepared by Obuntu Doctor", "Prepared locally");
    d["target"] = t;
    d["body"] = json!(body);
    d["hash"] = json!(text_hash(&format!("{}\n{}", gs(&d, "title"), body)));
    d
}

/// Everything a developer needs, as one redacted Markdown document.
pub fn bundle(p: &Value, diag: Option<&Value>, upstream: Option<&Value>) -> String {
    let empty = json!({});
    let diag = diag.filter(|d| truthy(d)).or_else(|| p.get("diagnosis").filter(|d| truthy(d))).unwrap_or(&empty);
    let org = p.get("origin").filter(|v| v.is_object()).unwrap_or(&empty);
    let count = p.get("count").map(pystr).unwrap_or_else(|| "1".into());
    let mut l: Vec<String> = vec![
        format!("# Obuntu Doctor report: {}", gs(p, "title")),
        String::new(),
        format!("- id: `{}`  kind: {}  status: {}", gs(p, "id"), gs(p, "kind"), gs(p, "status")),
        format!(
            "- seen {count}x, first {}, last {}{}",
            strftime("%Y-%m-%d %H:%M", gf(p, "first_seen")),
            strftime("%Y-%m-%d %H:%M", gf(p, "last_seen")),
            if p.get("regressed").map(truthy).unwrap_or(false) { format!(", came back after a fix {}x", pystr(&p["regressed"])) } else { String::new() }
        ),
        format!(
            "- belongs to: {}: `{}` path `{}` package `{}`",
            if gs(org, "origin") == "obuntu" { "Obuntu" } else { "third party" },
            pystr(gv(org, "component")),
            pystr(gv(org, "path")),
            if gs(org, "package").is_empty() { "-" } else { gs(org, "package") }
        ),
        format!("- source: {}", pystr(gv(p, "source"))),
        String::new(),
    ];
    if let Some(secs) = diag.get("context").and_then(|c| c.as_array()) {
        for s in secs {
            l.extend([format!("## {}", gs(s, "name")), "```".into(), gs(s, "text").to_string(), "```".into(), String::new()]);
        }
    }
    if let Some(fx) = diag.get("fixes").and_then(|f| f.as_array()).filter(|f| !f.is_empty()) {
        l.extend(["## Known fixes proposed".to_string(), String::new()]);
        for f in fx {
            l.push(format!("- **{}** ({}): {}\n  `{}`", gs(f, "title"), gs(f, "rule"), gs(f, "why"), fixes_text(f)));
        }
        l.push(String::new());
    }
    if let Some(done) = p.get("fixes_applied").and_then(|f| f.as_array()).filter(|f| !f.is_empty()) {
        l.extend(["## Fixes tried".to_string(), String::new()]);
        for f in done {
            l.push(format!("- {}: {} {}", gs(f, "title"), if f.get("ok").map(truthy).unwrap_or(false) { "ok" } else { "failed" }, gs(f, "verified")));
        }
        l.push(String::new());
    }
    if let Some(ans) = diag.get("ai").and_then(|a| a.get("answer")).and_then(|a| a.as_str()).filter(|a| !a.is_empty()) {
        l.extend(["## Local AI analysis (unverified)".to_string(), ans.to_string(), String::new()]);
    }
    if let Some(u) = upstream.filter(|u| truthy(u)) {
        l.extend([
            "## Where to report".to_string(),
            format!("{}: {}", pystr(gv(u, "where")), if gs(u, "url").is_empty() { "-" } else { gs(u, "url") }),
            String::new(),
        ]);
    }
    l.extend(["_Redacted on the reporter's computer: names, addresses, tokens, Wi-Fi/VPN names and the home folder are hidden._".to_string(), String::new()]);
    redact(&l.join("\n"))
}

pub fn fixes_text(f: &Value) -> String {
    fixes::describe(f).replace('\n', "; ")
}

// ---------------------------------------------------------------------------- patch (draft PR)

/// A patch is acceptable only if it is small, text-only and stays inside overlay/ or tests/.
pub fn validate_patch(diff: &str) -> (bool, String, Vec<String>) {
    static AB: OnceLock<Regex> = OnceLock::new();
    let ab = AB.get_or_init(|| Regex::new(r"^[ab]/").unwrap());
    let (mut files, mut changed): (Vec<String>, usize) = (vec![], 0);
    for ln in util::splitlines(diff) {
        if ln.starts_with("--- ") || ln.starts_with("+++ ") {
            let raw: String = ln.chars().skip(4).collect();
            let path = raw.split('\t').next().unwrap_or("").trim().to_string();
            if path == "/dev/null" {
                return (false, "new or deleted files are not allowed in an automatic patch".into(), vec![]);
            }
            let path = ab.replace(&path, "").into_owned();
            if path.split('/').any(|s| s == "..") || path.starts_with('/') || !PATCH_ROOTS.iter().any(|r| path.starts_with(r)) {
                return (false, format!("{path}: only files under overlay/ or tests/ may change"), vec![]);
            }
            if ln.starts_with("+++ ") {
                files.push(path);
            }
        } else if ["GIT binary patch", "old mode", "new mode", "rename ", "copy ", "deleted file", "new file"].iter().any(|x| ln.starts_with(x)) {
            return (false, "binary, mode or rename changes are not allowed".into(), vec![]);
        } else if (ln.is_empty() || ln.starts_with('+') || ln.starts_with('-')) && !(ln.starts_with("+++") || ln.starts_with("---")) {
            changed += 1;
        }
    }
    if files.is_empty() {
        return (false, "no file changes found".into(), vec![]);
    }
    let mut uniq = files.clone();
    uniq.sort();
    uniq.dedup();
    if uniq.len() > MAX_PATCH_FILES || changed > MAX_PATCH_LINES {
        return (false, format!("too big for an automatic patch ({} files, {changed} lines)", uniq.len()), vec![]);
    }
    (true, String::new(), uniq)
}

/// git apply --check in a scratch folder holding the installed copies of those files at their repo paths.
pub fn patch_applies(diff: &str, files: &[String], source_root: Option<&Path>) -> (bool, String) {
    let Ok(tmp) = util::temp_dir("doctor-patch-") else { return (false, "no scratch folder".into()) };
    let res = (|| {
        for f in files {
            let rel = f.strip_prefix("overlay/").unwrap_or(f);
            let src = source_root.unwrap_or(Path::new("/")).join(rel);
            if !src.is_file() {
                return (false, format!("{f}: the installed file was not found"));
            }
            let dst = tmp.join(f);
            if let Some(d) = dst.parent() {
                let _ = std::fs::create_dir_all(d);
            }
            if std::fs::copy(&src, &dst).is_err() {
                return (false, format!("{f}: the installed file was not found"));
            }
        }
        match util::run_full(&["git", "apply", "--check", "-"], Duration::from_secs(20), Some(diff), Some(&tmp), &[]) {
            Ok(r) => (r.code == 0, util::tail(r.stderr.trim(), 300)),
            Err(_) => (false, "git could not run".into()),
        }
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    res
}

pub const PATCH_PROMPT: &str = "You fix bugs in Obuntu (Ubuntu + Hyprland + Quickshell; scripts in Python/bash/QML). Below are a problem and the \
installed source of the file that most likely has the bug. Reply with ONLY JSON: {\"confidence\":\"high|medium|low\",\
\"explanation\":\"one or two sentences\",\"patch\":\"a unified diff, paths like a/overlay/usr/local/bin/NAME\"}. \
Only give confidence \"high\" when you can see the exact bug and the patch is small (under 40 changed lines). \
Otherwise use \"low\" and an empty patch.";

pub fn source_candidates(p: &Value) -> Vec<String> {
    let empty = json!({});
    let ev = p.get("evidence").filter(|v| v.is_object()).unwrap_or(&empty);
    let org = p.get("origin").filter(|v| v.is_object()).unwrap_or(&empty);
    let mut found: Vec<String> = vec![];
    let text = format!("{} {} {} {}", gs(org, "path"), gs(ev, "command line"), gs(ev, "executable"), gs(ev, "unit file"));
    for tok in text.split_whitespace() {
        if classify::obuntu_path(tok) && !found.iter().any(|f| f == tok) && ["/usr/local/bin/", "/usr/local/lib/obuntu/", "/usr/share/obuntu/"].iter().any(|p| tok.starts_with(p)) {
            found.push(tok.to_string());
        }
    }
    static R: OnceLock<Regex> = OnceLock::new();
    let rx = R.get_or_init(|| Regex::new(r#"File "(/usr/local/lib/obuntu/[^"]+|/usr/local/bin/obuntu-[^"]+)", line (\d+)"#).unwrap());
    let blob = dumps(ev).replace("\\n", "\n").replace("\\\"", "\"");
    for m in rx.captures_iter(&blob) {
        if !found.iter().any(|f| f == &m[1]) {
            found.push(m[1].to_string());
        }
    }
    found.truncate(2);
    found
}

/// Ask the AI for a small patch for an Obuntu problem. Returns {ok, patch, files, explanation} only when the AI is
/// confident AND the patch is small, stays in overlay/ or tests/ and applies to the installed file.
pub fn ai_patch(p: &Value, ai: &dyn Ai, allow_cloud: bool, root: Option<&Path>) -> Value {
    if p.get("origin").map(|o| gs(o, "origin")).unwrap_or("") != "obuntu" {
        return json!({"ok": false, "error": "Only problems in Obuntu's own code get a patch."});
    }
    let route = ai.route_note();
    if !route.get("ok").map(truthy).unwrap_or(false) {
        let note = match gs(&route, "note") {
            "" => "No AI is ready.",
            n => n,
        };
        return json!({"ok": false, "error": note});
    }
    if !route.get("local").map(truthy).unwrap_or(false) && !allow_cloud {
        return json!({"ok": false, "needs_consent": true, "error": gs(&route, "note"), "route": route});
    }
    let srcs = source_candidates(p);
    let base: PathBuf = root.map(|r| r.to_path_buf()).unwrap_or_else(|| PathBuf::from("/"));
    let mut texts = vec![];
    for s in srcs.iter().take(1) {
        if let Ok(b) = std::fs::read(base.join(s.trim_start_matches('/'))) {
            texts.push(format!("FILE {}:\n{}", format!("overlay{s}"), cap(&String::from_utf8_lossy(&b), 400, 7000)));
        }
    }
    if texts.is_empty() {
        return json!({"ok": false, "error": "The Obuntu file for this problem was not found, so no patch can be checked."});
    }
    let empty = json!({});
    let diag = p.get("diagnosis").filter(|d| d.is_object()).unwrap_or(&empty);
    let ctx = diag.get("context").cloned().unwrap_or(json!([]));
    let prompt = redact(&format!("{}\n\n{}", context::render_json(&ctx), texts.join("\n\n")));
    let (ans, _backend) = match ai.chat(&prompt, PATCH_PROMPT, gs(&route, "provider"), &route["model"]) {
        Ok(r) => r,
        Err(e) => return json!({"ok": false, "error": format!("The AI could not answer: {e}")}),
    };
    static J: OnceLock<Regex> = OnceLock::new();
    let data: Option<Value> = J.get_or_init(|| Regex::new(r"\{[\s\S]*\}").unwrap()).find(&ans).and_then(|m| serde_json::from_str(m.as_str()).ok()).filter(|d: &Value| d.is_object());
    let Some(data) = data else {
        return json!({"ok": false, "error": "The AI's answer could not be read as a patch."});
    };
    let patch = pystr(gv(&data, "patch"));
    if pystr(gv(&data, "confidence")) != "high" || !truthy(gv(&data, "patch")) || patch.trim().is_empty() {
        return json!({"ok": false, "error": "The AI is not confident enough in a small patch; the issue draft alone is better."});
    }
    let diff = format!("{}\n", patch.trim_end_matches('\n'));
    let (ok, why, files) = validate_patch(&diff);
    if !ok {
        return json!({"ok": false, "error": why});
    }
    let (ok, why) = patch_applies(&diff, &files, Some(&base));
    if !ok {
        return json!({"ok": false, "error": format!("The patch does not apply to the installed file: {why}")});
    }
    json!({"ok": true, "patch": diff, "files": files, "explanation": head(&redact(&pystr(gv(&data, "explanation"))), 400)})
}

pub fn draft_pr(p: &Value, patch: &Value, issue: &Value) -> Value {
    let comp = p.get("origin").map(|o| gs(o, "component")).filter(|c| !c.is_empty()).unwrap_or(gs(p, "subject"));
    let title = head(&redact(&format!("Fix {comp}: {}", gs(p, "title"))), 90);
    let files: Vec<&str> = patch["files"].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
    let body = redact(&format!(
        "{}\n\nFound by Obuntu Doctor. Files: {}\n\nDetails are in the linked issue draft below.\n\n---\n\n{}",
        gs(patch, "explanation"),
        files.join(", "),
        gs(issue, "body")
    ));
    let hash = text_hash(&format!("{title}\n{body}\n{}", gs(patch, "patch")));
    json!({"repo": REPO, "title": title, "body": body, "patch": patch["patch"], "files": patch["files"], "branch": format!("doctor/{}", gs(p, "id")), "hash": hash})
}

// ---------------------------------------------------------------------------- sending (owner-approved only)

/// Run gh / git: (exit code, stdout+stderr stripped).
pub type GhRun<'a> = &'a dyn Fn(&[&str], Option<&Path>) -> (i32, String);

pub fn gh(argv: &[&str], cwd: Option<&Path>) -> (i32, String) {
    let env = [("GIT_TERMINAL_PROMPT".to_string(), "0".to_string()), ("GH_PROMPT_DISABLED".to_string(), "1".to_string())];
    match util::run_full(argv, Duration::from_secs(90), None, cwd, &env) {
        Ok(r) => (r.code, format!("{}{}", r.stdout, r.stderr).trim().to_string()),
        Err(util::RunErr::NotFound) => (127, format!("{}: not found", argv.first().copied().unwrap_or(""))),
        Err(util::RunErr::Timeout) => (124, "timed out".into()),
        Err(util::RunErr::Other(e)) => (126, e),
    }
}

fn first_url(out: &str) -> Option<String> {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"https://\S+").unwrap()).find(out).map(|m| m.as_str().to_string())
}

/// Create the GitHub issue. `title`/`body` are EXACTLY the text the owner saw and approved (shown_hash must match).
pub fn submit_issue(title: &str, body: &str, approved: bool, shown_hash: &str, run: GhRun, allowed: &dyn Fn() -> (bool, String)) -> Value {
    let (ok, why) = allowed();
    if !ok {
        return json!({"ok": false, "error": why});
    }
    if !approved || shown_hash != text_hash(&format!("{title}\n{body}")) {
        return json!({"ok": false, "error": "The owner has not approved exactly this text."});
    }
    let (code, _) = run(&["gh", "auth", "status"], None);
    if code != 0 {
        return json!({"ok": false, "error": "GitHub is not signed in. Sign in with `gh auth login`, or copy the report and file it by hand."});
    }
    let Ok(tmp) = util::temp_file("doctor-issue-", ".md", body) else {
        return json!({"ok": false, "error": "Could not write the issue text."});
    };
    let tmp_s = tmp.to_string_lossy().into_owned();
    let (code, out) = run(&["gh", "issue", "create", "-R", REPO, "--title", title, "--body-file", &tmp_s], None);
    let _ = std::fs::remove_file(&tmp);
    let url = first_url(&out);
    json!({"ok": code == 0 && url.is_some(), "url": url.clone().unwrap_or_default(), "error": if code == 0 { String::new() } else { util::tail(&out, 300) }})
}

/// Fork, branch, commit the approved patch, push to the owner's fork and open a DRAFT pull request.
pub fn submit_pr(draft: &Value, approved: bool, shown_hash: &str, run: GhRun, allowed: &dyn Fn() -> (bool, String)) -> Value {
    let (ok, why) = allowed();
    if !ok {
        return json!({"ok": false, "error": why});
    }
    if !approved || shown_hash != gs(draft, "hash") {
        return json!({"ok": false, "error": "The owner has not approved exactly this pull request."});
    }
    let (ok, why, files) = validate_patch(gs(draft, "patch"));
    if !ok {
        return json!({"ok": false, "error": why});
    }
    if run(&["gh", "auth", "status"], None).0 != 0 {
        return json!({"ok": false, "error": "GitHub is not signed in."});
    }
    let Ok(work) = util::temp_dir("doctor-pr-") else {
        return json!({"ok": false, "error": "No scratch folder."});
    };
    let res = (|| -> Value {
        let (code, login) = run(&["gh", "api", "user", "-q", ".login"], None);
        let login = login.trim().lines().last().unwrap_or("").to_string();
        static L: OnceLock<Regex> = OnceLock::new();
        if code != 0 || !L.get_or_init(|| Regex::new(r"^[A-Za-z0-9-]{1,39}$").unwrap()).is_match(&login) {
            return json!({"ok": false, "error": "Could not find your GitHub account."});
        }
        run(&["gh", "repo", "fork", REPO, "--clone=false"], None);
        let repo = work.join("repo");
        let repo_s = repo.to_string_lossy().into_owned();
        let (code, out) = run(&["git", "clone", "--depth", "1", &format!("https://github.com/{REPO}.git"), &repo_s], None);
        if code != 0 {
            return json!({"ok": false, "error": format!("Could not download the Obuntu source: {}", util::tail(&out, 200))});
        }
        let pf = work.join("fix.patch");
        let _ = std::fs::write(&pf, gs(draft, "patch"));
        let pf_s = pf.to_string_lossy().into_owned();
        let branch = gs(draft, "branch").to_string();
        let title = gs(draft, "title").to_string();
        let fork_url = format!("https://github.com/{login}/{}.git", REPO.split('/').nth(1).unwrap_or(""));
        let mut add: Vec<&str> = vec!["git", "add", "--"];
        add.extend(files.iter().map(|f| f.as_str()));
        let cmds: Vec<Vec<&str>> = vec![
            vec!["git", "checkout", "-b", &branch],
            vec!["git", "apply", &pf_s],
            add,
            vec!["git", "commit", "-q", "-m", &title],
            vec!["git", "remote", "add", "fork", &fork_url],
            vec!["git", "push", "-q", "fork", &branch],
        ];
        for argv in &cmds {
            let (code, out) = run(argv, Some(&repo));
            if code != 0 {
                return json!({"ok": false, "error": format!("{} failed: {}", argv[1], util::tail(&out, 200))});
            }
        }
        let bf = work.join("body.md");
        let _ = std::fs::write(&bf, gs(draft, "body"));
        let bf_s = bf.to_string_lossy().into_owned();
        let head_ref = format!("{login}:{branch}");
        let (code, out) = run(&["gh", "pr", "create", "-R", REPO, "--draft", "--head", &head_ref, "--title", &title, "--body-file", &bf_s], None);
        let url = first_url(&out);
        json!({"ok": code == 0 && url.is_some(), "url": url.unwrap_or_default(), "error": if code == 0 { String::new() } else { util::tail(&out, 300) }})
    })();
    let _ = std::fs::remove_dir_all(&work);
    res
}
