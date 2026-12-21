//! obuntu-doctor command line (also what the Problems panel runs).

use serde_json::{json, Map, Value};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::context::{self, build_context};
use crate::events::{self, Notifier};
use crate::diagnose::{self, Ai};
use crate::fixes;
use crate::hooks::{self, Delivery};
use crate::report::{self, GhRun};
use crate::store::{save_config, Store};
use crate::util::{self, dumps, dumps_indent, gi, gs, gv, pystr, truthy, Runner};

pub const USAGE: &str = "obuntu-doctor: notices problems, explains them, and offers safe fixes. Nothing changes without your approval.
  list [--json]                       problems seen so far (newest first)
  show ID [--json|--markdown]         one problem with its context
  diagnose ID [--ai] [--allow-cloud]  collect context, run the known-fix rules; --ai adds a local AI explanation
  fix ID [FIXID] [--yes]              show the proposed fixes; run one after you approve it
  undo ID FIXID                       put a fix back (when it can be undone)
  report ID [--upstream|--pr|--bundle|--send ...]   draft a report (shown in full; nothing is sent without your OK)
  forget ID | --all                   delete from the history
  record --source notification|task ...   add a problem by hand (Obuntu's own tools do this)
  hook list|add|remove|test [ID]      manage opt-in zero-PII push webhooks and local hooks
  open [ID]                           show the Problems panel
  status | pause | resume             the service
  daemon                              the watcher (a user service, started at login)";

// ------------------------------------------------------------------------------------------ arguments

struct Spec {
    pos: &'static [&'static str],
    flags: &'static [&'static str],
    opts: &'static [&'static str],
}

fn spec(cmd: &str) -> Option<Spec> {
    Some(match cmd {
        "list" => Spec { pos: &[], flags: &["--json"], opts: &[] },
        "show" => Spec { pos: &["id"], flags: &["--json", "--markdown"], opts: &[] },
        "diagnose" => Spec { pos: &["id"], flags: &["--ai", "--allow-cloud", "--preview", "--json"], opts: &["--text"] },
        "fix" => Spec { pos: &["id", "fixid"], flags: &["--yes", "--json"], opts: &[] },
        "undo" => Spec { pos: &["id", "fixid"], flags: &["--yes"], opts: &[] },
        "report" => Spec {
            pos: &["id"],
            flags: &["--upstream", "--pr", "--bundle", "--send", "--send-pr", "--yes", "--stdin", "--json", "--allow-cloud"],
            opts: &["--out", "--hash"],
        },
        "forget" => Spec { pos: &["id"], flags: &["--all"], opts: &[] },
        "record" => Spec { pos: &[], flags: &[], opts: &["--source", "--title", "--body", "--component", "--log", "--code"] },
        "open" => Spec { pos: &["id"], flags: &[], opts: &[] },
        "focus" => Spec { pos: &[], flags: &[], opts: &[] },
        "hook" => Spec { pos: &["action", "arg"], flags: &["--json", "--disabled"], opts: &["--name", "--url", "--secret", "--min-delta", "--min-seconds"] },
        "status" => Spec { pos: &[], flags: &["--json"], opts: &[] },
        "pause" | "resume" | "daemon" => Spec { pos: &[], flags: &[], opts: &[] },
        _ => return None,
    })
}

const COMMANDS: [&str; 15] = ["list", "show", "diagnose", "fix", "undo", "report", "forget", "record", "open", "focus", "hook", "status", "pause", "resume", "daemon"];

#[derive(Default)]
struct Args {
    cmd: String,
    pos: HashMap<&'static str, String>,
    flags: HashSet<String>,
    opts: HashMap<String, String>,
}

impl Args {
    fn flag(&self, f: &str) -> bool {
        self.flags.contains(f)
    }
    fn opt(&self, o: &str) -> Option<&str> {
        self.opts.get(o).map(|s| s.as_str())
    }
    fn p(&self, n: &str) -> Option<&str> {
        self.pos.get(n).map(|s| s.as_str())
    }
}

enum Parsed {
    Help,
    Version,
    NoCommand,
    Run(Args),
    Error(String),
}

/// argparse's idea of "this looks like an option": starts with '-', is not a lone '-', has no space in it and is
/// not a negative number.
fn looks_like_option(tok: &str) -> bool {
    if !tok.starts_with('-') || tok.len() < 2 || tok.contains(' ') {
        return false;
    }
    let rest = &tok[1..];
    let numeric = !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit() || c == '.') && rest.chars().any(|c| c.is_ascii_digit()) && rest.matches('.').count() <= 1;
    !numeric
}

fn parse(argv: &[String]) -> Parsed {
    let mut i = 0;
    // the program-level options come before the subcommand
    while i < argv.len() {
        match argv[i].as_str() {
            "-h" | "--help" => return Parsed::Help,
            "--version" | "-V" => return Parsed::Version,
            s if s.starts_with('-') && s.len() > 1 => return Parsed::Error(format!("unrecognized arguments: {s}")),
            _ => break,
        }
    }
    let Some(cmd) = argv.get(i) else { return Parsed::NoCommand };
    let Some(sp) = spec(cmd) else {
        return Parsed::Error(format!("argument cmd: invalid choice: '{cmd}' (choose from {})", COMMANDS.iter().map(|c| format!("'{c}'")).collect::<Vec<_>>().join(", ")));
    };
    let mut a = Args { cmd: cmd.clone(), ..Default::default() };
    let mut positionals: Vec<String> = vec![];
    let mut only_pos = false;
    i += 1;
    while i < argv.len() {
        let tok = &argv[i];
        i += 1;
        if only_pos || !looks_like_option(tok) {
            positionals.push(tok.clone());
            continue;
        }
        if tok == "--" {
            only_pos = true;
            continue;
        }
        if tok == "-h" || tok == "--help" {
            return Parsed::Help;
        }
        let (name, inline) = match tok.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_string(), Some(v.to_string())),
            _ => (tok.clone(), None),
        };
        // exact match, else a unique abbreviation (argparse allows --allow for --allow-cloud)
        let all: Vec<&str> = sp.flags.iter().chain(sp.opts.iter()).copied().collect();
        let resolved = if all.contains(&name.as_str()) {
            Some(name.clone())
        } else if name.starts_with("--") {
            let hits: Vec<&&str> = all.iter().filter(|o| o.starts_with(name.as_str())).collect();
            if hits.len() == 1 { Some(hits[0].to_string()) } else { None }
        } else {
            None
        };
        let Some(r) = resolved else {
            return Parsed::Error(format!("unrecognized arguments: {tok}"));
        };
        if sp.flags.contains(&r.as_str()) {
            if inline.is_some() {
                return Parsed::Error(format!("argument {r}: ignored explicit argument '{}'", inline.unwrap()));
            }
            a.flags.insert(r);
        } else {
            let val = match inline {
                Some(v) => v,
                None => match argv.get(i) {
                    Some(v) if !looks_like_option(v) => {
                        i += 1;
                        v.clone()
                    }
                    _ => return Parsed::Error(format!("argument {r}: expected one argument")),
                },
            };
            if r == "--source" && !["notification", "task"].contains(&val.as_str()) {
                return Parsed::Error(format!("argument --source: invalid choice: '{val}' (choose from 'notification', 'task')"));
            }
            if ["--code", "--min-delta", "--min-seconds"].contains(&r.as_str()) && val.trim().parse::<i64>().is_err() {
                return Parsed::Error(format!("argument {r}: invalid int value: '{val}'"));
            }
            a.opts.insert(r, val);
        }
    }
    if positionals.len() > sp.pos.len() {
        return Parsed::Error(format!("unrecognized arguments: {}", positionals[sp.pos.len()..].join(" ")));
    }
    for (n, v) in sp.pos.iter().zip(positionals) {
        a.pos.insert(n, v);
    }
    Parsed::Run(a)
}

// ------------------------------------------------------------------------------------------ the program

pub struct Cli<'a> {
    pub store: &'a Store,
    pub run: Runner<'a>,
    /// Runs one fix step (replaced by the tests).
    pub exec: &'a dyn Fn(&[String]) -> (i32, String),
    pub ai: &'a dyn Ai,
    pub delivery: Delivery,
    pub env: events::Env<'a>,
    pub gh: GhRun<'a>,
    pub allowed: &'a dyn Fn() -> (bool, String),
    pub verify_wait: Duration,
    pub out: RefCell<Box<dyn Write + 'a>>,
    pub err: RefCell<Box<dyn Write + 'a>>,
    pub stdin: RefCell<Box<dyn BufRead + 'a>>,
    pub tty: bool,
    /// Where the Problems panel lives (the user's, then the system one).
    pub panels: Vec<PathBuf>,
    /// Folder for the hand-over files of `open`/`focus` ($XDG_RUNTIME_DIR).
    pub runtime_dir: Option<PathBuf>,
}

impl<'a> Cli<'a> {
    fn say(&self, s: &str) {
        let _ = writeln!(self.out.borrow_mut(), "{s}");
    }
    fn warn(&self, s: &str) {
        let _ = writeln!(self.err.borrow_mut(), "{s}");
    }

    fn out(&self, obj: &Value, as_json: bool, text: &str) {
        self.say(&if as_json {
            dumps(obj)
        } else if !text.is_empty() {
            text.to_string()
        } else {
            dumps_indent(obj, 1)
        });
    }

    fn need(&self, pid: Option<&str>) -> Option<Value> {
        let pid = pid.unwrap_or("");
        let p = self.store.get(pid);
        if p.is_none() {
            self.warn(&format!("obuntu-doctor: no problem '{pid}' (see: obuntu-doctor list)"));
        }
        p
    }

    fn confirm(&self, question: &str) -> bool {
        if !self.tty {
            return false;
        }
        let _ = write!(self.out.borrow_mut(), "{question} [y/N] ");
        let _ = self.out.borrow_mut().flush();
        let mut line = String::new();
        let _ = self.stdin.borrow_mut().read_line(&mut line);
        line.trim().to_lowercase() == "y"
    }

    fn dispatch_hooks(&self) -> impl Fn(&Value, bool) + use<'_, 'a> {
        move |p: &Value, is_new: bool| {
            hooks::dispatch(p, is_new, self.store, None, &self.delivery);
        }
    }

    pub fn main(&self, argv: &[String]) -> i32 {
        let a = match parse(argv) {
            Parsed::Help => {
                self.say(USAGE);
                return 0;
            }
            Parsed::Version => {
                self.say(&format!("obuntu-doctor {}", env!("CARGO_PKG_VERSION")));
                return 0;
            }
            Parsed::NoCommand => {
                self.say(USAGE);
                return 2;
            }
            Parsed::Error(e) => {
                self.warn(&format!("usage: {USAGE}\nobuntu-doctor: error: {e}"));
                return 2;
            }
            Parsed::Run(a) => a,
        };
        match a.cmd.as_str() {
            "pause" | "resume" => {
                let mut cfg = self.store.config();
                cfg.enabled = a.cmd == "resume";
                if let Err(e) = save_config(&self.store.paths, &cfg) {
                    self.warn(&format!("obuntu-doctor: could not save the setting: {e}"));
                    return 1;
                }
                self.say(if cfg.enabled { "Obuntu Doctor is watching again." } else { "Obuntu Doctor is paused: nothing new is recorded." });
                0
            }
            "daemon" => {
                let notifier = Notifier::system(self.store);
                let dispatch = self.dispatch_hooks();
                crate::daemon::serve(self.store, None, true, &notifier, &self.env, &dispatch)
            }
            "list" => self.cmd_list(&a),
            "show" => self.cmd_show(&a),
            "diagnose" => self.cmd_diagnose(&a),
            "fix" => self.cmd_fix(&a),
            "undo" => self.cmd_undo(&a),
            "report" => self.cmd_report(&a),
            "forget" => self.cmd_forget(&a),
            "record" => self.cmd_record(&a),
            "open" => self.cmd_open(&a),
            "focus" => self.cmd_focus(),
            "hook" => self.cmd_hook(&a),
            _ => self.cmd_status(&a),
        }
    }

    // ---------------------------------------------------------------------------------------- list / show

    fn cmd_list(&self, a: &Args) -> i32 {
        let rows: Vec<Value> = self.store.all().iter().map(public).collect();
        if a.flag("--json") {
            self.say(&dumps(&Value::Array(rows)));
            return 0;
        }
        if rows.is_empty() {
            self.say("No problems recorded.");
        }
        for r in &rows {
            let origin = match gs(r, "origin") {
                "" => "?",
                o => o,
            };
            self.say(&format!("{}  {:<9} x{:<3} {:<11} {}", gs(r, "id"), gs(r, "status"), pystr(gv(r, "count")), origin, gs(r, "title")));
        }
        0
    }

    fn cmd_show(&self, a: &Args) -> i32 {
        let Some(p) = self.need(a.p("id")) else { return 1 };
        if a.flag("--markdown") {
            self.say(&report::bundle(&p, None, None));
        } else {
            self.out(&p, a.flag("--json"), "");
        }
        0
    }

    // ---------------------------------------------------------------------------------------- diagnose

    fn opts(&self) -> diagnose::Opts<'static> {
        diagnose::Opts::system()
    }

    fn fix_rows(fixes_list: &[Value]) -> Vec<Value> {
        fixes_list.iter().map(fix_row).collect()
    }

    fn cmd_diagnose(&self, a: &Args) -> i32 {
        let Some(p) = self.need(a.p("id")) else { return 1 };
        let (diag, _ctx) = diagnose::diagnose(&p, self.store, self.run, &self.opts());
        let p = self.store.get(gs(&p, "id")).unwrap_or(p);
        let fixes_list = diag["fixes"].as_array().cloned().unwrap_or_default();
        let mut res = json!({"id": p["id"], "fixes": Self::fix_rows(&fixes_list), "advice": diag["advice"],
                             "origin": p.get("origin").map(|o| o["origin"].clone()).unwrap_or(Value::Null)});
        if a.flag("--ai") || a.flag("--preview") {
            res["ai_preview"] = diagnose::ai_preview(&diag["context"], self.ai);
            if a.flag("--ai") {
                res["ai"] = diagnose::ai_explain(&p, self.store, self.ai, a.flag("--allow-cloud"), a.opt("--text"));
            }
        }
        if a.flag("--json") {
            self.say(&dumps(&res));
            return 0;
        }
        self.say(gs(&p, "title"));
        if let Some(s) = diag["context"].as_array().and_then(|c| c.first()) {
            self.say(gs(s, "text"));
        }
        for adv in diag["advice"].as_array().cloned().unwrap_or_default() {
            self.say(&format!("• {}", adv.as_str().unwrap_or("")));
        }
        if fixes_list.is_empty() {
            let id = gs(&p, "id");
            self.say(&format!("\nNo known fix matches. Try: obuntu-doctor diagnose {id} --ai   or   obuntu-doctor report {id}"));
        }
        for f in res["fixes"].as_array().cloned().unwrap_or_default() {
            self.say(&format!(
                "\nFix {}: {}\n  {}\n  runs: {}{}",
                gs(&f, "id"),
                gs(&f, "title"),
                gs(&f, "why"),
                gs(&f, "command"),
                if f.get("reversible").map(truthy).unwrap_or(false) { "\n  can be undone" } else { "" }
            ));
        }
        if a.flag("--ai") {
            let r = &res["ai"];
            let ans = if gs(r, "answer").is_empty() { gs(r, "error") } else { gs(r, "answer") };
            self.say(&format!("\nAI: {ans}"));
        }
        0
    }

    // ---------------------------------------------------------------------------------------- fix / undo

    fn cmd_fix(&self, a: &Args) -> i32 {
        let Some(mut p) = self.need(a.p("id")) else { return 1 };
        if !p.get("diagnosis").map(truthy).unwrap_or(false) {
            diagnose::diagnose(&p, self.store, self.run, &self.opts());
        }
        if let Some(fresh) = self.store.get(gs(&p, "id")) {
            p = fresh;
        }
        let diag = p.get("diagnosis").cloned().unwrap_or(json!({}));
        let shown_all = diag["fixes"].as_array().cloned().unwrap_or_default();
        let Some(fixid) = a.p("fixid") else {
            let rows = Self::fix_rows(&shown_all);
            let text = if rows.is_empty() {
                "No fixes proposed.".to_string()
            } else {
                rows.iter().map(|r| format!("{}: {}\n   runs: {}", gs(r, "id"), gs(r, "title"), gs(r, "command"))).collect::<Vec<_>>().join("\n")
            };
            self.out(&Value::Array(rows), a.flag("--json"), &text);
            return 0;
        };
        // regenerate from the rules (never run stored commands) and refuse if it changed since it was shown
        let ctx = build_context(&p, self.run, Path::new(context::APT_HISTORY), Path::new(context::RELEASE), None);
        let ts = diag.get("ts").and_then(|t| t.as_f64());
        let fresh = fixes::propose(&p, &ctx, self.run, None, ts);
        let shown = shown_all.iter().find(|f| gs(f, "id") == fixid);
        let f = fresh.iter().find(|f| gs(f, "id") == fixid);
        let (Some(f), Some(shown)) = (f, shown) else {
            self.warn("That fix is no longer offered, or changed since it was shown. Run diagnose again.");
            return 1;
        };
        if !fixes::same_steps(shown, f) {
            self.warn("That fix is no longer offered, or changed since it was shown. Run diagnose again.");
            return 1;
        }
        let approved = a.flag("--yes") || self.confirm(&format!("Run this?\n{}\n", fixes::describe(f)));
        if !approved {
            self.say("Not approved: nothing was changed.");
            return 1;
        }
        let res = match fixes::apply(f, true, self.exec) {
            Ok(r) => r,
            Err(e) => {
                self.warn(e);
                return 1;
            }
        };
        let mut verified: Option<bool> = None;
        if res.ok {
            std::thread::sleep(self.verify_wait);
            verified = fixes::verify(f, &ctx, self.run);
        }
        let ok = res.ok && verified != Some(false);
        let item = json!({"fix": f["id"], "title": f["title"], "ts": util::now() as i64, "ok": ok,
                          "verified": match verified { Some(true) => "(verified: running again)", Some(false) => "(still not running)", None => "" },
                          "undo": f["undo"]});
        self.store.append(gs(&p, "id"), "fixes_applied", item);
        if ok {
            self.store.update(gs(&p, "id"), vec![("status", json!("fixed"))]);
        }
        let can_undo = f.get("undo").map(truthy).unwrap_or(false);
        self.out(
            &json!({"ok": ok, "ran": res.ok, "verified": verified, "output": res.output, "can_undo": can_undo}),
            a.flag("--json"),
            &format!("{}{}", if ok { "Done. " } else { "It did not work. " }, res.output),
        );
        if ok { 0 } else { 1 }
    }

    fn cmd_undo(&self, a: &Args) -> i32 {
        let Some(p) = self.need(a.p("id")) else { return 1 };
        let mut applied: Vec<Value> = p.get("fixes_applied").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let idx = applied.iter().rposition(|x| Some(gs(x, "fix")) == a.p("fixid") && x.get("undo").map(truthy).unwrap_or(false));
        let steps = idx.and_then(|i| fixes::undo_steps(applied[i].get("undo")));
        let (Some(steps), Some(idx)) = (steps, idx) else {
            self.warn("Nothing to undo for that fix.");
            return 1;
        };
        let described = steps.iter().map(|s| s.join(" ")).collect::<Vec<_>>().join("; ");
        if !(a.flag("--yes") || self.confirm(&format!("Undo: {described}"))) {
            return 1;
        }
        for s in &steps {
            let (code, text) = (self.exec)(s);
            if code != 0 {
                self.warn(&format!("Undo failed: {text}"));
                return 1;
            }
        }
        applied[idx]["undone"] = json!(util::now() as i64);
        self.store.update(gs(&p, "id"), vec![("fixes_applied", Value::Array(applied)), ("status", json!("diagnosed"))]);
        self.say("Undone.");
        0
    }

    // ---------------------------------------------------------------------------------------- report

    fn cmd_report(&self, a: &Args) -> i32 {
        let Some(mut p) = self.need(a.p("id")) else { return 1 };
        if !p.get("diagnosis").map(truthy).unwrap_or(false) {
            diagnose::diagnose(&p, self.store, self.run, &self.opts());
        }
        if let Some(fresh) = self.store.get(gs(&p, "id")) {
            p = fresh;
        }
        let diag = p.get("diagnosis").cloned().unwrap_or(json!({}));
        let obuntu = p.get("origin").map(|o| gs(o, "origin")) == Some("obuntu");
        let (allowed, why) = (self.allowed)();
        let json_out = a.flag("--json");
        if a.flag("--bundle") {
            let up = if obuntu { None } else { Some(report::upstream_target(&p, self.run)) };
            let text = report::bundle(&p, Some(&diag), up.as_ref());
            if let Some(path) = a.opt("--out") {
                use std::os::unix::fs::OpenOptionsExt;
                let r = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path).and_then(|mut f| f.write_all(text.as_bytes()));
                if let Err(e) = r {
                    self.warn(&format!("obuntu-doctor: cannot write {path}: {e}"));
                    return 1;
                }
                self.say(path);
            } else {
                self.say(&text);
            }
            return 0;
        }
        if a.flag("--send") || a.flag("--send-pr") {
            if !allowed {
                self.warn(&why);
                return 1;
            }
            if !obuntu {
                self.warn("Only problems in Obuntu's own code are reported to the Obuntu project. Use --upstream for the text to file with the app's maker.");
                return 1;
            }
            let data: Option<Value> = if a.flag("--stdin") {
                let mut s = String::new();
                let _ = std::io::Read::read_to_string(&mut *self.stdin.borrow_mut(), &mut s);
                match serde_json::from_str::<Value>(&s) {
                    Ok(v) => Some(v),
                    Err(e) => {
                        self.warn(&format!("obuntu-doctor: the text on stdin is not JSON: {e}"));
                        return 1;
                    }
                }
            } else {
                None
            };
            let mut yes = a.flag("--yes");
            let mut hash = a.opt("--hash").unwrap_or("").to_string();
            let res = if a.flag("--send-pr") {
                let draft: Value = self.store.load_draft(gs(&p, "id"), "pr.json").and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
                if draft.is_null() {
                    self.warn("No pull request draft: run report ID --pr first.");
                    return 1;
                }
                report::submit_pr(&draft, yes, &hash, self.gh, self.allowed)
            } else {
                let (title, body) = match data.as_ref().filter(|d| truthy(d)) {
                    Some(d) => (gs(d, "title").to_string(), gs(d, "body").to_string()),
                    None => {
                        let d = report::draft_issue(&p, Some(&diag));
                        let (t, b) = (gs(&d, "title").to_string(), gs(&d, "body").to_string());
                        if !yes && self.confirm(&format!("Send this issue to {}?\n\n{t}\n\n{b}", report::REPO)) {
                            yes = true;
                            hash = gs(&d, "hash").to_string();
                        }
                        (t, b)
                    }
                };
                let shown = if hash.is_empty() { report::text_hash(&format!("{title}\n{body}")) } else { hash.clone() };
                report::submit_issue(&title, &body, yes, &shown, self.gh, self.allowed)
            };
            if res.get("ok").map(truthy).unwrap_or(false) {
                self.store.append(
                    gs(&p, "id"),
                    "reports",
                    json!({"kind": if a.flag("--send-pr") { "pr" } else { "issue" }, "url": res["url"], "ts": util::now() as i64}),
                );
                self.store.update(gs(&p, "id"), vec![("status", json!("reported"))]);
            }
            let text = if !gs(&res, "url").is_empty() { gs(&res, "url") } else { gs(&res, "error") };
            self.out(&res, json_out, text);
            return if res.get("ok").map(truthy).unwrap_or(false) { 0 } else { 1 };
        }
        if !obuntu || a.flag("--upstream") {
            let d = report::draft_upstream(&p, self.run, Some(&diag));
            self.store.save_draft(gs(&p, "id"), "upstream.md", gs(&d, "body"));
            let mut o = d.clone();
            o["origin"] = json!(if obuntu { "obuntu" } else { "third-party" });
            let t = &d["target"];
            let url = if gs(t, "url").is_empty() { "(no known address)" } else { gs(t, "url") };
            self.out(&o, json_out, &format!("File this with {}: {}\n{}\n\n# {}\n\n{}", gs(t, "where"), url, gs(t, "how"), gs(&d, "title"), gs(&d, "body")));
            return 0;
        }
        let d = report::draft_issue(&p, Some(&diag));
        self.store.save_draft(gs(&p, "id"), "issue.md", &format!("{}\n\n{}", gs(&d, "title"), gs(&d, "body")));
        let mut res = d.clone();
        res["allowed"] = json!(allowed);
        res["why"] = json!(why);
        res["origin"] = json!("obuntu");
        if a.flag("--pr") && allowed {
            let pat = report::ai_patch(&p, self.ai, a.flag("--allow-cloud"), None);
            if pat.get("ok").map(truthy).unwrap_or(false) {
                let pr = report::draft_pr(&p, &pat, &d);
                self.store.save_draft(gs(&p, "id"), "pr.json", &dumps(&pr));
                res["pr"] = pr;
            }
            res["patch"] = pat;
        }
        if json_out {
            self.say(&dumps(&res));
        } else {
            let head = if !allowed { format!("(Reporting is switched off: {why})") } else { format!("Draft issue for {} (nothing is sent until you approve it)", gs(&d, "repo")) };
            self.say(&format!("{head}\n\n# {}\n\n{}", gs(&d, "title"), gs(&d, "body")));
            if let Some(pr) = res.get("pr") {
                self.say(&format!("\n--- Draft pull request (always a draft) ---\n{}\n\n{}", gs(pr, "title"), gs(pr, "patch")));
            } else if a.flag("--pr") {
                let e = res.get("patch").map(|p| gs(p, "error").to_string()).unwrap_or_else(|| why.clone());
                self.say(&format!("\nNo pull request: {e}"));
            }
        }
        0
    }

    // ---------------------------------------------------------------------------------------- the rest

    fn cmd_forget(&self, a: &Args) -> i32 {
        if !a.flag("--all") && a.p("id").is_none() {
            self.warn("obuntu-doctor forget ID | --all");
            return 2;
        }
        let n = if a.flag("--all") {
            self.store.forget(None)
        } else {
            let Some(p) = self.need(a.p("id")) else { return 1 };
            self.store.forget(Some(gs(&p, "id")))
        };
        self.say(&format!("Forgot {n} problem(s)."));
        0
    }

    fn cmd_record(&self, a: &Args) -> i32 {
        let title = a.opt("--title").unwrap_or("");
        let ev = if a.opt("--source") == Some("task") {
            events::event_from_task(title, a.opt("--log").unwrap_or(""), a.opt("--code").and_then(|c| c.trim().parse().ok()), self.run)
        } else {
            events::event_from_notification(title, a.opt("--body").unwrap_or(""), a.opt("--component").unwrap_or(""), self.run)
        };
        let notifier = Notifier::system(self.store);
        // Short-lived CLI invocation: deliver hooks synchronously (bounded by curl's 5 s timeout)
        // so the process doesn't exit and abort the webhook thread mid-request.
        let mut sync_delivery = self.delivery.clone();
        sync_delivery.async_mode = false;
        let dispatch = |p: &Value, is_new: bool| {
            hooks::dispatch(p, is_new, self.store, None, &sync_delivery);
        };
        let p = events::ingest(Some(ev), self.store, Some(&notifier), &dispatch);
        self.say(p.as_ref().map(|p| gs(p, "id")).unwrap_or(""));
        0
    }

    fn cmd_open(&self, a: &Args) -> i32 {
        for cfg in &self.panels {
            if cfg.is_file() {
                if let Some(id) = a.p("id") {
                    let base = self.runtime_dir.clone().unwrap_or_else(|| PathBuf::from("/tmp")).join("obuntu");
                    if std::fs::create_dir_all(&base).is_ok() && self.runtime_dir.is_some() {
                        let _ = std::fs::write(base.join("doctor-focus"), id);
                    }
                }
                let c = cfg.to_string_lossy().into_owned();
                return match util::run_full(&["qs", "-p", &c, "ipc", "call", "panel", "open", "problems"], Duration::from_secs(30), None, None, &[]) {
                    Ok(r) => r.code,
                    Err(_) => 127,
                };
            }
        }
        self.warn("The Problems panel is not available here. Use: obuntu-doctor list");
        1
    }

    /// The problem the notification's Diagnose click asked for (printed once, then forgotten).
    fn cmd_focus(&self) -> i32 {
        let f = self.runtime_dir.clone().unwrap_or_else(|| PathBuf::from("/tmp")).join("obuntu").join("doctor-focus");
        let Ok(text) = std::fs::read_to_string(&f) else { return 0 };
        let _ = std::fs::remove_file(&f);
        self.say(text.trim());
        0
    }

    fn cmd_status(&self, a: &Args) -> i32 {
        let (allowed, why) = (self.allowed)();
        let cfg = self.store.config();
        let rows = self.store.all();
        let open = rows.iter().filter(|r| matches!(gs(r, "status"), "new" | "diagnosed")).count();
        let res = json!({"enabled": cfg.enabled, "notify": cfg.notify, "problems": rows.len(), "open": open, "reporting_allowed": allowed, "reporting_note": why});
        self.out(&res, a.flag("--json"), &format!("Obuntu Doctor is {}: {open} open of {} problems.", if cfg.enabled { "on" } else { "paused" }, rows.len()));
        0
    }

    fn cmd_hook(&self, a: &Args) -> i32 {
        let action = a.p("action").unwrap_or("list");
        let hooks_file = &self.store.paths.hooks;
        let mut cfg = hooks::load_hooks(hooks_file);
        let json_out = a.flag("--json");
        let webhooks: Vec<Value> = cfg["webhooks"].as_array().cloned().unwrap_or_default();
        match action {
            "list" => {
                let whs: Vec<Value> = webhooks
                    .iter()
                    .map(|w| {
                        json!({
                            "name": gs(w, "name"),
                            "url": hooks::redact_url(gs(w, "url")),
                            "enabled": w.get("enabled").map(truthy).unwrap_or(true),
                            "min_repeat_delta": if w.get("min_repeat_delta").is_some() { gi(w, "min_repeat_delta") } else { hooks::DEFAULT_MIN_DELTA },
                            "min_repeat_seconds": if w.get("min_repeat_seconds").is_some() { gi(w, "min_repeat_seconds") } else { hooks::DEFAULT_MIN_SECONDS },
                            "secret": if w.get("secret").map(truthy).unwrap_or(false) { "configured" } else { "none" },
                        })
                    })
                    .collect();
                let cmds = cfg["commands"].as_array().cloned().unwrap_or_default();
                if json_out {
                    self.say(&dumps(&json!({"webhooks": whs, "commands": cmds})));
                } else {
                    if whs.is_empty() && cmds.is_empty() {
                        self.say("No hooks configured (offline by default).");
                    }
                    for w in &whs {
                        let name = if gs(w, "name").is_empty() { "(unnamed)" } else { gs(w, "name") };
                        let state = if w["enabled"].as_bool().unwrap_or(true) { "on" } else { "off" };
                        self.say(&format!(
                            "{:<20} {:<4} {}  (delta>={}, wait>={}s, secret={})",
                            name,
                            state,
                            gs(w, "url"),
                            pystr(&w["min_repeat_delta"]),
                            pystr(&w["min_repeat_seconds"]),
                            gs(w, "secret")
                        ));
                    }
                    for c in &cmds {
                        self.say(&format!("command: {}", c.as_array().map(|l| l.iter().map(|x| x.as_str().unwrap_or("")).collect::<Vec<_>>().join(" ")).unwrap_or_default()));
                    }
                }
                0
            }
            "add" => {
                let name = a.opt("--name").unwrap_or("").trim().to_string();
                let url = a.opt("--url").unwrap_or("").trim().to_string();
                if name.is_empty() || url.is_empty() {
                    self.warn("usage: obuntu-doctor hook add --name NAME --url HTTPS_URL [--secret SECRET] [--min-delta 10] [--min-seconds 1800]");
                    return 2;
                }
                if !hooks::url_allowed(&url) {
                    self.warn("Refused: webhook URL must use https:// (or loopback http://localhost).");
                    return 2;
                }
                let num = |o: &str, d: i64| a.opt(o).and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(d);
                let entry = json!({
                    "name": name, "url": url, "enabled": !a.flag("--disabled"),
                    "min_repeat_delta": num("--min-delta", hooks::DEFAULT_MIN_DELTA),
                    "min_repeat_seconds": num("--min-seconds", hooks::DEFAULT_MIN_SECONDS),
                    "secret": a.opt("--secret").unwrap_or(""),
                });
                let mut list: Vec<Value> = webhooks.into_iter().filter(|w| gs(w, "name") != name).collect();
                list.push(entry.clone());
                cfg["webhooks"] = Value::Array(list);
                if let Err(e) = hooks::save_hooks(hooks_file, &cfg) {
                    self.warn(&format!("obuntu-doctor: could not save the hooks: {e}"));
                    return 1;
                }
                self.out(
                    &json!({"ok": true, "name": name, "url": hooks::redact_url(&url), "enabled": entry["enabled"]}),
                    json_out,
                    &format!("Saved hook {name} -> {}", hooks::redact_url(&url)),
                );
                0
            }
            "remove" => {
                let target = a.p("arg").filter(|s| !s.is_empty()).or(a.opt("--name")).unwrap_or("").trim().to_string();
                if target.is_empty() {
                    self.warn("usage: obuntu-doctor hook remove NAME");
                    return 2;
                }
                let before = webhooks.len();
                let list: Vec<Value> = webhooks.into_iter().filter(|w| gs(w, "name") != target).collect();
                if list.len() == before {
                    self.warn(&format!("No hook named '{target}'."));
                    return 1;
                }
                cfg["webhooks"] = Value::Array(list);
                if let Err(e) = hooks::save_hooks(hooks_file, &cfg) {
                    self.warn(&format!("obuntu-doctor: could not save the hooks: {e}"));
                    return 1;
                }
                self.out(&json!({"ok": true, "removed": target}), json_out, &format!("Removed hook {target}."));
                0
            }
            "test" => {
                let prob = match a.p("arg") {
                    Some(id) => match self.need(Some(id)) {
                        Some(p) => Some(p),
                        None => return 1,
                    },
                    None => None,
                };
                let mut d = self.delivery.clone();
                d.async_mode = false;
                let results = hooks::test_hooks(prob.as_ref(), a.opt("--name"), hooks_file, &d);
                if results.is_empty() {
                    let msg = "No enabled hooks to test.";
                    self.out(&json!({"ok": false, "results": [], "error": msg}), json_out, msg);
                    return 1;
                }
                let all_ok = results.iter().all(|r| r.get("ok").map(truthy).unwrap_or(false));
                let lines: Vec<String> = results
                    .iter()
                    .map(|r| {
                        let who = if truthy(gv(r, "name")) { pystr(&r["name"]) } else { pystr(gv(r, "command")) };
                        let detail = ["status", "error"].iter().map(|k| gv(r, k)).find(|v| truthy(v)).map(pystr).unwrap_or_else(|| "dispatched".into());
                        format!("{who}: {} ({detail})", if r.get("ok").map(truthy).unwrap_or(false) { "ok" } else { "FAILED" })
                    })
                    .collect();
                self.out(&json!({"ok": all_ok, "results": results}), json_out, &lines.join("\n"));
                if all_ok { 0 } else { 1 }
            }
            other => {
                self.warn(&format!("unknown hook action: {other}"));
                2
            }
        }
    }
}

/// The list row (the panel): no evidence or context blobs.
pub fn public(p: &Value) -> Value {
    let empty = json!({});
    let d = p.get("diagnosis").filter(|d| d.is_object()).unwrap_or(&empty);
    let org = p.get("origin").filter(|o| o.is_object()).unwrap_or(&empty);
    let mut m = Map::new();
    for k in ["id", "title", "kind", "subject", "status", "count", "first_seen", "last_seen", "source", "regressed"] {
        m.insert(k.to_string(), p.get(k).cloned().unwrap_or(Value::Null));
    }
    m.insert("origin".into(), org.get("origin").cloned().unwrap_or(Value::Null));
    m.insert("component".into(), org.get("component").cloned().unwrap_or(Value::Null));
    m.insert("diagnosed".into(), json!(truthy(d)));
    m.insert("fixes".into(), json!(d.get("fixes").and_then(|f| f.as_array()).map(|a| a.len()).unwrap_or(0)));
    m.insert("applied".into(), json!(p.get("fixes_applied").and_then(|f| f.as_array()).map(|a| a.len()).unwrap_or(0)));
    m.insert("reports".into(), p.get("reports").cloned().unwrap_or(json!([])));
    Value::Object(m)
}

fn fix_row(f: &Value) -> Value {
    let mut m = Map::new();
    for k in ["id", "title", "why", "root", "reversible", "risk"] {
        m.insert(k.to_string(), f.get(k).cloned().unwrap_or(Value::Null));
    }
    m.insert("command".into(), json!(fixes::describe(f)));
    Value::Object(m)
}

/// `main()` for the real program.
pub fn run_system(args: &[String]) -> i32 {
    use std::io::BufReader;
    let paths = crate::store::Paths::from_env();
    let store = Store::new(paths);
    let verify_wait = std::env::var("OBUNTU_DOCTOR_VERIFY_WAIT").ok().and_then(|v| v.parse::<f64>().ok()).unwrap_or(2.0);
    let home = util::home_dir();
    let cli = Cli {
        store: &store,
        run: &util::sys_run,
        exec: &fixes::exec,
        ai: &crate::ai::PyAi,
        delivery: Delivery::system(),
        env: events::Env::system(),
        gh: &report::gh,
        allowed: &report::reporting_allowed,
        verify_wait: Duration::from_secs_f64(verify_wait.max(0.0)),
        out: RefCell::new(Box::new(std::io::stdout())),
        err: RefCell::new(Box::new(std::io::stderr())),
        stdin: RefCell::new(Box::new(BufReader::new(std::io::stdin()))),
        tty: unsafe { libc::isatty(0) } == 1,
        panels: vec![home.join(".config/quickshell/obuntu/shell.qml"), PathBuf::from("/usr/share/obuntu/quickshell/shell.qml")],
        runtime_dir: util::env_nonempty("XDG_RUNTIME_DIR").map(PathBuf::from),
    };
    cli.main(args)
}
