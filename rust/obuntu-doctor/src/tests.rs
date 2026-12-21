//! Offline tests for Obuntu Doctor: grouping, redaction, classification, fix rules, report drafts, patch checks,
//! push hooks and sending through a FAKE gh (local git repos only; nothing touches GitHub or any AI).
//! Everything is made up. Ported 1:1 from the Python `doctor_tests.py` (+ the hook tests of PR #79).

use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::classify::{self, Args};
use crate::cli::Cli;
use crate::context::{self, build_context};
use crate::daemon;
use crate::diagnose::{self, Ai};
use crate::events::{self, Env, Notifier};
use crate::fixes;
use crate::hooks::{self, Delivery, Poster, Spawner};
use crate::redact::{self, redact, redact_with};
use crate::report;
use crate::store::{self as st, Paths, Store};
use crate::util::{self, dumps, gs, Runner};

const SECRETS: [&str; 8] = [
    "zyxqa-user", "Zyxqa Person", "203.0.113.77", "zyxqa.person@example.invalid", "ghp_A1b2C3d4E5f6G7h8I9j0K1l2M3n4", "hunter2zyxqa", "aa:bb:cc:11:22:33",
    "zyxqa-box",
];
const DIRTY: &str = "failed for zyxqa-user (Zyxqa Person) on zyxqa-box from 203.0.113.77 mail zyxqa.person@example.invalid \
token ghp_A1b2C3d4E5f6G7h8I9j0K1l2M3n4 password=hunter2zyxqa mac aa:bb:cc:11:22:33 in /home/zyxqa-user/Documents";

type Entry = HashMap<String, String>;

fn no_runner(_: &[&str]) -> String {
    String::new()
}

/// A runner that answers from a table: the first row whose key the command line starts with.
fn fake_runner(table: &[(&str, &str)]) -> impl Fn(&[&str]) -> String {
    let rows: Vec<(String, String)> = table.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    move |argv: &[&str]| {
        let key = argv.join(" ");
        rows.iter().find(|(p, _)| key.starts_with(p.as_str())).map(|(_, v)| v.clone()).unwrap_or_default()
    }
}

fn uid() -> u32 {
    unsafe { libc::getuid() }
}

struct Cd {
    name: String,
    sig: String,
    exe: String,
    cmd: Option<String>,
    uid: u32,
    pid: String,
}

fn cd() -> Cd {
    Cd { name: "obuntu-widget".into(), sig: "SIGSEGV".into(), exe: "/usr/local/bin/obuntu-widget".into(), cmd: None, uid: uid(), pid: "4242".into() }
}

impl Cd {
    fn name(mut self, v: &str) -> Cd {
        self.name = v.into();
        self
    }
    fn sig(mut self, v: &str) -> Cd {
        self.sig = v.into();
        self
    }
    fn exe(mut self, v: &str) -> Cd {
        self.exe = v.into();
        self
    }
    fn cmd(mut self, v: &str) -> Cd {
        self.cmd = Some(v.into());
        self
    }
    fn uid(mut self, v: u32) -> Cd {
        self.uid = v;
        self
    }
    fn build(self) -> Entry {
        let cmdline = self.cmd.clone().unwrap_or_else(|| format!("/usr/bin/python3 {} serve", self.exe));
        let mut e = Entry::new();
        for (k, v) in [
            ("MESSAGE_ID", events::MSG_COREDUMP.to_string()),
            ("COREDUMP_SIGNAL_NAME", self.sig.clone()),
            ("COREDUMP_EXE", self.exe.clone()),
            ("COREDUMP_COMM", self.name.clone()),
            ("COREDUMP_PID", self.pid.clone()),
            ("COREDUMP_UID", self.uid.to_string()),
            ("COREDUMP_CMDLINE", cmdline),
            ("MESSAGE", format!("Process {} ({}) dumped core.", self.pid, self.name)),
        ] {
            e.insert(k.to_string(), v);
        }
        e
    }
}

fn coredump() -> Entry {
    cd().build()
}

fn unitfail(unit: &str, user: bool, result: &str) -> Entry {
    let mut e = Entry::new();
    e.insert("MESSAGE_ID".into(), events::MSG_UNIT_FAILURE.into());
    e.insert("UNIT_RESULT".into(), result.into());
    e.insert("MESSAGE".into(), format!("{unit}: Failed with result '{result}'."));
    e.insert(if user { "USER_UNIT" } else { "UNIT" }.into(), unit.into());
    if user {
        e.insert("_UID".into(), uid().to_string());
    }
    e
}

fn demo_fail() -> Entry {
    unitfail("obuntu-demo.service", false, "exit-code")
}

fn line(e: &Entry) -> String {
    serde_json::to_string(e).unwrap()
}

fn j(v: &str) -> Value {
    serde_json::from_str(v).unwrap()
}

fn sys_env(run: Runner, coredump: bool) -> Env {
    Env { run, coredump, uid: uid() }
}

// ------------------------------------------------------------------------------------------ fixtures

#[derive(Clone)]
struct Buf(Rc<RefCell<Vec<u8>>>);

impl Write for Buf {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(Default)]
struct FakeAi {
    route: RefCell<Value>,
    answer: String,
    calls: RefCell<Vec<(String, String)>>,
}

impl FakeAi {
    fn with(route: Value, answer: &str) -> FakeAi {
        FakeAi { route: RefCell::new(route), answer: answer.to_string(), calls: RefCell::new(vec![]) }
    }
}

impl Ai for FakeAi {
    fn route_note(&self) -> Value {
        let r = self.route.borrow().clone();
        if r.is_null() { json!({"ok": false, "local": true, "provider": "", "model": null, "note": "No AI is ready."}) } else { r }
    }
    fn chat(&self, prompt: &str, _system: &str, provider: &str, _model: &Value) -> Result<(String, String), String> {
        self.calls.borrow_mut().push((prompt.to_string(), provider.to_string()));
        Ok((self.answer.clone(), "local-model".to_string()))
    }
}

type Posts = Arc<Mutex<Vec<(String, Vec<(String, String)>, Vec<u8>)>>>;

fn fake_poster(posts: &Posts, reply: Result<u16, String>) -> Poster {
    let posts = posts.clone();
    Arc::new(move |url: &str, headers: &[(String, String)], body: &[u8]| {
        if reply.is_ok() {
            posts.lock().unwrap().push((url.to_string(), headers.to_vec(), body.to_vec()));
        }
        reply.clone()
    })
}

type Spawned = Arc<Mutex<Vec<(Vec<String>, HashMap<String, String>)>>>;

fn fake_spawn(spawned: &Spawned) -> Spawner {
    let spawned = spawned.clone();
    Arc::new(move |argv: &[String], env: &HashMap<String, String>| {
        spawned.lock().unwrap().push((argv.to_vec(), env.clone()));
        Ok(())
    })
}

fn delivery(posts: &Posts, spawned: &Spawned, reply: Result<u16, String>) -> Delivery {
    Delivery { poster: fake_poster(posts, reply), spawn: fake_spawn(spawned), async_mode: false }
}

fn header<'a>(h: &'a [(String, String)], name: &str) -> Option<&'a str> {
    h.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
}

struct Fx {
    tmp: PathBuf,
    store: Store,
    popups: Rc<RefCell<Vec<Vec<String>>>>,
}

impl Fx {
    fn new() -> Fx {
        let tmp = util::temp_dir("doctor-test-").unwrap();
        Fx { store: Store::new(Paths::under(&tmp)), tmp, popups: Rc::new(RefCell::new(vec![])) }
    }

    fn notifier(&self) -> Notifier<'_> {
        let popups = self.popups.clone();
        Notifier::new(&self.store, Box::new(move |argv| popups.borrow_mut().push(argv)))
    }

    fn feed_with(&self, entries: &[Entry], env: &Env) -> usize {
        let n = self.notifier();
        daemon::handle_lines(entries.iter().map(line), &self.store, &n, env, &|_p, _new| {})
    }

    fn feed(&self, entries: &[Entry]) -> usize {
        self.feed_with(entries, &sys_env(&no_runner, true))
    }

    fn feed_run(&self, entries: &[Entry], run: Runner) -> usize {
        self.feed_with(entries, &sys_env(run, true))
    }

    fn popup_titles(&self) -> Vec<String> {
        self.popups.borrow().iter().map(|p| p[p.len() - 3].clone()).collect()
    }

    fn first(&self) -> Value {
        self.store.all().remove(0)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.tmp.join(name)
    }

    fn none(&self) -> PathBuf {
        self.tmp.join("none")
    }

    fn set_enabled(&self, on: bool) {
        let mut c = self.store.config();
        c.enabled = on;
        st::save_config(&self.store.paths, &c).unwrap();
    }

    /// Run the CLI against this store with the given fakes.
    fn cli_with(&self, args: &[&str], run: Runner, exec: &dyn Fn(&[String]) -> (i32, String), ai: &dyn Ai, d: Delivery, stdin: &str) -> (i32, String, String) {
        let (out, err) = (Buf(Rc::new(RefCell::new(vec![]))), Buf(Rc::new(RefCell::new(vec![]))));
        let allowed = || (true, String::new());
        let code = {
            let cli = Cli {
                store: &self.store,
                run,
                exec,
                ai,
                delivery: d,
                env: sys_env(run, true),
                gh: &report::gh,
                allowed: &allowed,
                verify_wait: Duration::ZERO,
                out: RefCell::new(Box::new(out.clone())),
                err: RefCell::new(Box::new(err.clone())),
                stdin: RefCell::new(Box::new(std::io::Cursor::new(stdin.as_bytes().to_vec()))),
                tty: false,
                panels: vec![],
                runtime_dir: Some(self.path("run")),
            };
            let argv: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            cli.main(&argv)
        };
        let s = |b: &Buf| String::from_utf8_lossy(&b.0.borrow()).into_owned();
        (code, s(&out), s(&err))
    }

    fn run_cli(&self, args: &[&str]) -> (i32, String, String) {
        let none_exec = |_: &[String]| (0, String::new());
        let posts: Posts = Default::default();
        let spawned: Spawned = Default::default();
        self.cli_with(args, &no_runner, &none_exec, &FakeAi::default(), delivery(&posts, &spawned, Ok(200)), "")
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.tmp);
    }
}

// ------------------------------------------------------------------------------------------ CollectorTests

#[test]
fn repeats_group_into_one_problem_and_one_notification() {
    let f = Fx::new();
    f.feed(&[coredump(), coredump(), coredump()]);
    let rows = f.store.all();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["count"], 3);
    assert_eq!(f.popups.borrow().len(), 1);
    assert!(f.popups.borrow()[0].join(" ").contains("Diagnose"));
    assert!(f.popup_titles()[0].contains("stopped unexpectedly"));
}

#[test]
fn a_crashing_service_is_one_problem_in_either_order() {
    let f = Fx::new();
    let mut crash = cd().name("zyxqa-svc").exe("/opt/zyxqa/svc").build();
    crash.insert("COREDUMP_USER_UNIT".into(), "zyxqa-svc.service".into());
    let fail = unitfail("zyxqa-svc.service", true, "core-dump");
    f.feed(&[crash.clone(), fail.clone()]);
    let kinds = |f: &Fx| f.store.all().iter().map(|p| gs(p, "kind").to_string()).collect::<Vec<_>>();
    assert_eq!(kinds(&f), ["crash"]);
    f.store.forget(None);
    f.popups.borrow_mut().clear();
    f.feed(&[fail, crash]);
    assert_eq!(kinds(&f), ["crash"]);
    // an ordinary failure of the same service (not a crash) is still its own problem
    f.feed(&[unitfail("zyxqa-svc.service", true, "exit-code")]);
    let mut k = kinds(&f);
    k.sort();
    assert_eq!(k, ["crash", "unit"]);
}

#[test]
fn crashed_unit_without_systemd_coredump_is_a_crash() {
    let f = Fx::new();
    let env = sys_env(&no_runner, false);
    let fail = unitfail("zyxqa-svc.service", true, "core-dump");
    f.feed_with(&[fail.clone(), fail], &env);
    let rows = f.store.all();
    assert_eq!(rows.iter().map(|p| (gs(p, "kind").to_string(), p["count"].as_i64().unwrap())).collect::<Vec<_>>(), [("crash".to_string(), 2)]);
    assert!(gs(&rows[0], "title").contains("stopped unexpectedly"));
    // an ordinary failure is still a failed unit
    f.feed_with(&[unitfail("zyxqa-svc.service", true, "exit-code")], &env);
    let mut k: Vec<String> = f.store.all().iter().map(|p| gs(p, "kind").to_string()).collect();
    k.sort();
    assert_eq!(k, ["crash", "unit"]);
}

#[test]
fn crash_without_coredump_reads_signal_and_scope_from_the_unit_log() {
    let log = "zyxqa-svc.service: Main process exited, code=dumped, status=11/SEGV\n";
    let run = move |a: &[&str]| if a[0] == "journalctl" { log.to_string() } else { String::new() };
    let ev = events::event_from_journal(&unitfail("zyxqa-svc.service", true, "core-dump"), &sys_env(&run, false)).unwrap();
    assert_eq!((gs(&ev, "kind"), gs(&ev["evidence"], "signal"), gs(&ev["evidence"], "scope")), ("crash", "SIGSEGV", "user"));
}

#[test]
fn crashed_unit_with_systemd_coredump_stays_a_unit_event() {
    let ev = events::event_from_journal(&unitfail("zyxqa-svc.service", true, "signal"), &sys_env(&no_runner, true)).unwrap();
    assert_eq!(gs(&ev, "kind"), "unit");
}

#[test]
fn different_signal_is_a_different_problem() {
    let f = Fx::new();
    f.feed(&[cd().sig("SIGSEGV").build(), cd().sig("SIGABRT").build()]);
    assert_eq!(f.store.all().len(), 2);
}

#[test]
fn pop_ups_are_rate_limited_then_summarised() {
    let f = Fx::new();
    let many: Vec<Entry> = (0..6).map(|i| cd().name(&format!("app{i}")).exe(&format!("/opt/app{i}/bin")).build()).collect();
    f.feed(&many);
    assert_eq!(f.store.all().len(), 6);
    let titles = f.popup_titles();
    assert_eq!(&titles[..2], ["app0 stopped unexpectedly", "app1 stopped unexpectedly"]);
    assert_eq!(titles[2], "1 more problem found", "singular for one");
    assert!(f.popups.borrow().len() <= 3);
}

#[test]
fn a_fixed_problem_that_comes_back_is_new_again() {
    let f = Fx::new();
    f.feed(&[demo_fail()]);
    let pid = gs(&f.first(), "id").to_string();
    f.store.update(&pid, vec![("status", json!("fixed"))]);
    f.feed(&[demo_fail()]);
    let p = f.store.get(&pid).unwrap();
    assert_eq!((gs(&p, "status"), p["regressed"].as_i64().unwrap(), f.popups.borrow().len()), ("new", 1, 2));
}

#[test]
fn dismissed_repeat_stays_quiet() {
    let f = Fx::new();
    f.feed(&[demo_fail()]);
    f.store.update(gs(&f.first(), "id"), vec![("status", json!("dismissed"))]);
    f.feed(&[demo_fail()]);
    assert_eq!(f.popups.borrow().len(), 1);
}

#[test]
fn journal_filters() {
    let env = sys_env(&no_runner, true);
    let ev = |e: &Entry| events::event_from_journal(e, &env);
    assert!(ev(&cd().sig("SIGTERM").build()).is_none());
    assert!(ev(&cd().uid(4321).build()).is_none());
    assert!(ev(&cd().uid(0).build()).is_some()); // a system service
    assert!(ev(&unitfail("systemd-coredump@0-1-2.service", false, "exit-code")).is_none());
    let mut other = unitfail("x.service", true, "exit-code");
    other.insert("_UID".into(), "4321".into());
    assert!(ev(&other).is_none());
    assert!(ev(&Entry::from([("MESSAGE_ID".to_string(), "nope".to_string())])).is_none());
    assert!(ev(&Entry::new()).is_none());
}

#[test]
fn odd_lines_never_stop_the_service() {
    let f = Fx::new();
    let n = f.notifier();
    let odd = json!({"MESSAGE_ID": events::MSG_COREDUMP, "COREDUMP_SIGNAL_NAME": ["x"]}).to_string();
    let lines = vec!["not json".to_string(), odd, "[1,2]".to_string(), line(&coredump())];
    let got = daemon::handle_lines(lines.into_iter(), &f.store, &n, &sys_env(&no_runner, true), &|_, _| {});
    assert_eq!(got, 1);
}

#[test]
fn the_service_loop_reads_a_stream_and_fails_when_it_ends_on_its_own() {
    let f = Fx::new();
    let file = f.path("stream.jsonl");
    std::fs::write(&file, format!("{}\n{}\n", line(&coredump()), line(&coredump()))).unwrap();
    let n = f.notifier();
    let argv = vec!["cat".to_string(), file.to_string_lossy().into_owned()];
    let code = daemon::serve(&f.store, Some(argv), false, &n, &sys_env(&no_runner, true), &|_, _| {});
    // journalctl never ends by itself: systemd restarts us
    assert_eq!((code, f.first()["count"].as_i64().unwrap()), (1, 2));
}

#[test]
fn failed_units_found_at_start() {
    let r = fake_runner(&[("systemctl --user --failed", "obuntu-a.service loaded failed failed A\n"), ("systemctl --failed", "ssh.service loaded failed failed S\n")]);
    let got = daemon::failed_units(&r);
    let mut names: Vec<String> = got.iter().map(|e| e.get("USER_UNIT").or(e.get("UNIT")).cloned().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["obuntu-a.service", "ssh.service"]);
}

#[test]
fn error_notifications_and_failed_tasks_are_recorded_quietly() {
    let f = Fx::new();
    let n = f.notifier();
    let noop = |_: &Value, _: bool| {};
    events::ingest(Some(events::event_from_notification("Capture failed", "no screen", "obuntu-capture", &no_runner)), &f.store, Some(&n), &noop);
    for _ in 0..2 {
        events::ingest(Some(events::event_from_task("Installing updates", "E: broken", Some(100), &no_runner)), &f.store, Some(&n), &noop);
    }
    let rows: HashMap<String, Value> = f.store.all().into_iter().map(|p| (gs(&p, "kind").to_string(), p)).collect();
    assert_eq!(rows["task"]["count"], 2);
    assert_eq!(rows["error"]["origin"]["origin"], "obuntu");
    assert!(f.popups.borrow().is_empty()); // they already had their own notification
}

#[test]
fn pause_records_nothing() {
    let f = Fx::new();
    f.set_enabled(false);
    f.feed(&[coredump()]);
    assert!(f.store.all().is_empty());
}

// ------------------------------------------------------------------------------------------ StoreAndRedactionTests

#[test]
fn history_is_redacted_private_and_deletable() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fx::new();
    let ev = events::make_event(
        "error",
        "demo",
        &format!("Failed: {DIRTY}"),
        &events::Ev { source: "notification", component: "demo", evidence: vec![("message", DIRTY.to_string())], ..Default::default() },
        &no_runner,
    );
    f.store.record(&ev, None);
    let raw = std::fs::read_to_string(&f.store.file).unwrap();
    for s in SECRETS {
        assert!(!raw.contains(s), "{s}");
    }
    assert_eq!(std::fs::metadata(&f.store.file).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(&f.store.root).unwrap().permissions().mode() & 0o777, 0o700);
    assert_eq!(f.store.forget(None), 1);
    assert!(f.store.all().is_empty());
}

#[test]
fn size_caps_drop_oldest_handled_first() {
    let f = Fx::new();
    for i in 0..(st::MAX_PROBLEMS + 10) {
        let mut e = events::make_event(
            "error",
            &format!("a{i}"),
            &format!("t{i}"),
            &events::Ev { source: "task", extra_fp: &format!("x{i}x"), evidence: vec![("message", "m".into())], ..Default::default() },
            &no_runner,
        );
        e["fp"] = json!(format!("{i:010}"));
        f.store.record(&e, Some(1000.0 + i as f64));
    }
    let rows = f.store.all();
    assert_eq!(rows.len(), st::MAX_PROBLEMS);
    assert_eq!(gs(&rows[0], "id"), format!("{:010}", st::MAX_PROBLEMS + 9));
}

#[test]
fn evidence_is_capped() {
    let f = Fx::new();
    let e = events::make_event("error", "x", "t", &events::Ev { source: "task", evidence: vec![("log", "L".repeat(50000))], ..Default::default() }, &no_runner);
    let (p, _) = f.store.record(&e, None);
    assert!(util::clen(gs(&p["evidence"], "log")) <= st::MAX_EVIDENCE);
}

#[test]
fn old_handled_problems_expire_but_new_ones_stay() {
    let f = Fx::new();
    let mk = |s: &str| events::make_event("error", s, s, &events::Ev { source: "task", ..Default::default() }, &no_runner);
    let (a, b) = (mk("old"), mk("older"));
    f.store.record(&a, Some(util::now() - 90.0 * 86400.0));
    f.store.update(gs(&a, "fp"), vec![("status", json!("dismissed"))]);
    f.store.record(&b, Some(util::now() - 90.0 * 86400.0));
    f.store.record(&mk("now"), None);
    let mut subjects: Vec<String> = f.store.all().iter().map(|p| gs(p, "subject").to_string()).collect();
    subjects.sort();
    assert_eq!(subjects, ["now", "older"]);
}

#[test]
fn numbers_do_not_split_a_problem() {
    assert_eq!(st::fingerprint("error", "x", "Update 42 failed at 10:31"), st::fingerprint("error", "x", "Update 43 failed at 11:02"));
}

#[test]
fn fingerprints_match_the_python_ones() {
    // hashlib.sha1(b"crash|obuntu-widget|sigsegv").hexdigest()[:10]
    assert_eq!(st::fingerprint("crash", "Obuntu-Widget", "SIGSEGV"), "8c27c87809");
    assert_eq!(st::normalise("Update 0x1F failed at 10:31   now"), "update # failed at #:# now");
}

#[test]
fn extra_redaction_of_machine_ids() {
    let t = redact("disk 5f1c2b3a-1111-2222-3333-444455556666 and serial number: ABC1234567 USER=zyxqa");
    assert!(!t.contains("5f1c2b3a"));
    assert!(!t.contains("ABC1234567"));
    assert!(!t.contains("USER=zyxqa"));
}

#[test]
fn redaction_covers_the_ask_ai_patterns() {
    let t = redact_with(
        "Authorization: Bearer abcdef123456\nurl https://bob:pw@host.example/x?token=abc123 ip6 fe80::1ff:fe23:4567:890a wifi \"Home Wifi\" mac 00:11:22:33:44:55 /root/x /run/user/1000/x",
        &[],
    );
    for gone in ["abcdef123456", "bob:pw", "abc123", "fe80::1ff", "00:11:22:33:44:55", "/root/", "/run/user/1000"] {
        assert!(!t.contains(gone), "{gone} in {t}");
    }
    assert!(t.contains("<hidden>") && t.contains("<ip>") && t.contains("<mac>") && t.contains("/run/user/<uid>"), "{t}");
    // clock times are not IPv6 addresses
    assert!(redact_with("at 10:00:35 it stopped", &[]).contains("10:00:35"));
    let long = redact_with("key 0123456789abcdef0123456789abcdef01234567x end", &[]);
    assert!(long.contains("<token>"), "{long}");
    assert_eq!(redact_with("hello Zyxqa-Box!", &["zyxqa-box".to_string()]), "hello <name>!");
    assert_eq!(redact_with("zyxqa-boxes stay", &["zyxqa-box".to_string()]), "zyxqa-boxes stay");
}

#[test]
fn private_names_are_filtered_and_longest_first() {
    let names = redact::private_names(&["Jane Roe".to_string(), "ab".to_string(), "root".to_string(), "Jane".to_string()], &|| vec!["Home Wifi".to_string()]);
    assert!(names.windows(2).all(|w| util::clen(&w[0]) >= util::clen(&w[1])));
    assert!(names.contains(&"Jane Roe".to_string()) && names.contains(&"Home Wifi".to_string()) && names.contains(&"Jane".to_string()));
    assert!(!names.contains(&"ab".to_string()) && !names.contains(&"root".to_string()));
}

#[test]
fn cap_keeps_the_end_of_a_log() {
    let log: String = (0..100).map(|i| format!("line {i}\n")).collect();
    let c = redact::cap(&log, 5, 3000);
    assert_eq!(c, "line 95\nline 96\nline 97\nline 98\nline 99");
    let long = redact::cap(&"y".repeat(5000), 40, 100);
    assert_eq!(util::clen(&long), 101);
    assert!(long.starts_with('…'));
}

// ------------------------------------------------------------------------------------------ ClassifyTests

fn cls(exe: &str, cmdline: &str, unit: &str, run: Runner) -> classify::Classified {
    classify::classify(&Args { exe, cmdline, unit, ..Default::default() }, run)
}

#[test]
fn obuntu_script_run_by_python_is_obuntu() {
    let c = cls("/usr/bin/python3.14", "/usr/bin/python3 /usr/local/bin/obuntu-phone serve", "", &no_runner);
    assert_eq!((c.origin.as_str(), c.component.as_str()), ("obuntu", "obuntu-phone"));
    assert_eq!(classify::repo_path(&c.path), "overlay/usr/local/bin/obuntu-phone");
}

#[test]
fn quickshell_with_obuntu_config_is_obuntu() {
    assert_eq!(cls("/usr/bin/qs", "qs -p /usr/share/obuntu/quickshell/shell.qml", "", &no_runner).origin, "obuntu");
}

#[test]
fn obuntu_unit_and_package() {
    assert_eq!(cls("", "", "obuntu-phone.service", &no_runner).origin, "obuntu");
    let r = fake_runner(&[("dpkg -S", "obuntu-desktop: /usr/bin/odd\n")]);
    assert_eq!(cls("/usr/bin/odd", "", "", &r).origin, "obuntu");
}

#[test]
fn third_party() {
    let r = fake_runner(&[("dpkg -S", "firefox: /usr/bin/firefox\n")]);
    let c = cls("/usr/bin/firefox", "/usr/bin/firefox", "", &r);
    assert_eq!((c.origin.as_str(), c.package.as_str()), ("third-party", "firefox"));
    assert_eq!(cls("/home/x/Apps/Thing.AppImage", "", "", &no_runner).origin, "third-party");
    assert_eq!(cls("", "", "ssh.service", &no_runner).origin, "third-party");
}

#[test]
fn a_lookalike_path_is_not_obuntu() {
    assert_eq!(cls("/opt/obuntu-fake/bin/x", "", "", &no_runner).origin, "third-party");
    assert_eq!(classify::repo_path("/etc/passwd"), "");
}

#[test]
fn generic_chromium_thread_names_are_classified_from_the_executable() {
    // an Electron app whose crashing thread is "CrBrowserMain": the program is obuntu-mac, not "CrBrowserMain"
    let c = classify::classify(&Args { exe: "/opt/obuntu-mac/obuntu-mac", component: "CrBrowserMain", ..Default::default() }, &no_runner);
    assert_eq!((c.origin.as_str(), c.component.as_str()), ("obuntu", "obuntu-mac"));
    for thread in ["CrGpuMain", "CrRendererMain", "ThreadPoolForeground", "ThreadPoolForeg", "Chrome_IOThread", "Chrome_ChildIOT"] {
        let c = classify::classify(&Args { exe: "/opt/Slack/slack", component: thread, ..Default::default() }, &no_runner);
        assert_eq!((c.origin.as_str(), c.component.as_str()), ("third-party", "slack"), "{thread}");
    }
    // without an executable there is nothing better to say; an ordinary name is left alone
    assert_eq!(classify::classify(&Args { component: "CrBrowserMain", ..Default::default() }, &no_runner).component, "CrBrowserMain");
    assert_eq!(classify::classify(&Args { exe: "/opt/x/tool", component: "worker", ..Default::default() }, &no_runner).component, "worker");
}

#[test]
fn a_chromium_crash_is_named_after_the_program_not_the_thread() {
    let f = Fx::new();
    let e = cd().name("CrBrowserMain").exe("/opt/obuntu-mac/obuntu-mac").cmd("/opt/obuntu-mac/obuntu-mac --type=browser").build();
    f.feed(&[e]);
    let p = f.first();
    assert_eq!((gs(&p, "subject"), gs(&p, "title")), ("obuntu-mac", "obuntu-mac stopped unexpectedly"));
    assert_eq!((gs(&p["origin"], "origin"), gs(&p["origin"], "component")), ("obuntu", "obuntu-mac"));
    assert_eq!(gs(&p["evidence"], "thread"), "CrBrowserMain");
    // someone else's Electron app stays third-party but is still named properly
    f.store.forget(None);
    f.feed(&[cd().name("CrGpuMain").exe("/opt/Slack/slack").build()]);
    let p = f.first();
    assert_eq!((gs(&p["origin"], "origin"), gs(&p["origin"], "component"), gs(&p, "subject")), ("third-party", "slack", "slack"));
}

// ------------------------------------------------------------------------------------------ FixRuleTests

struct Rules<'a>(&'a Fx);

impl Rules<'_> {
    fn prob(&self, ev: Entry, run: Runner) -> Value {
        self.0.feed_run(&[ev], run);
        self.0.first()
    }

    fn fx(&self, p: &Value, run: Runner, history: Option<&Path>, home: Option<&Path>, now: Option<f64>) -> (Vec<Value>, context::Context) {
        let none = self.0.none();
        let ctx = build_context(p, run, history.unwrap_or(&none), &none, None);
        (fixes::propose(p, &ctx, run, home, now), ctx)
    }
}

fn ids(fl: &[Value]) -> Vec<String> {
    fl.iter().map(|f| gs(f, "id").to_string()).collect()
}

fn steps(f: &Value) -> Value {
    f["steps"].clone()
}

#[test]
fn failed_system_unit_gets_a_restart_that_needs_the_password() {
    let f = Fx::new();
    let r = Rules(&f);
    let p = r.prob(unitfail("ssh.service", false, "exit-code"), &no_runner);
    let run = fake_runner(&[("systemctl show", "LoadState=loaded\nActiveState=failed\nResult=exit-code\n")]);
    let (fl, _) = r.fx(&p, &run, None, None, None);
    assert_eq!(ids(&fl), ["restart-unit"]);
    assert_eq!(steps(&fl[0]), json!([["pkexec", "systemctl", "restart", "ssh.service"]]));
    assert_eq!(fl[0]["root"], true);
}

#[test]
fn user_unit_restart_needs_no_password_and_resets_a_start_limit() {
    let f = Fx::new();
    let r = Rules(&f);
    let p = r.prob(unitfail("obuntu-demo.service", true, "start-limit-hit"), &no_runner);
    let run = fake_runner(&[("systemctl --user show", "LoadState=loaded\nResult=start-limit-hit\n")]);
    let (fl, _) = r.fx(&p, &run, None, None, None);
    assert_eq!(steps(&fl[0]), json!([["systemctl", "--user", "reset-failed", "obuntu-demo.service"], ["systemctl", "--user", "restart", "obuntu-demo.service"]]));
    assert_eq!(fl[0]["root"], false);
}

#[test]
fn masked_unit_gets_nothing() {
    let f = Fx::new();
    let r = Rules(&f);
    let p = r.prob(unitfail("x.service", false, "exit-code"), &no_runner);
    assert!(r.fx(&p, &fake_runner(&[("systemctl show", "LoadState=masked\n")]), None, None, None).0.is_empty());
}

#[test]
fn risky_system_units_never_get_a_one_click_restart() {
    let f = Fx::new();
    let r = Rules(&f);
    for u in ["systemd-cryptsetup@dm_crypt\\x2d0.service", "systemd-logind.service", "gdm.service", "dbus.service"] {
        let p = r.prob(unitfail(u, false, "exit-code"), &no_runner);
        assert!(r.fx(&p, &fake_runner(&[("systemctl show", "LoadState=loaded\n")]), None, None, None).0.is_empty(), "{u}");
        f.store.forget(None);
    }
}

#[test]
fn unit_name_must_be_clean() {
    let f = Fx::new();
    let r = Rules(&f);
    let mut p = r.prob(unitfail("x.service", false, "exit-code"), &no_runner);
    p["unit"] = json!("x.service; rm -rf ~");
    p["evidence"]["unit"] = json!("x.service; rm -rf ~");
    assert!(r.fx(&p, &no_runner, None, None, None).0.is_empty());
}

#[test]
fn quickshell_crash_uses_obuntus_own_restart() {
    let f = Fx::new();
    let r = Rules(&f);
    let p = r.prob(cd().name("quickshell").exe("/usr/bin/quickshell").cmd("quickshell -p /usr/share/obuntu/quickshell/shell.qml").build(), &no_runner);
    let (fl, _) = r.fx(&p, &no_runner, None, None, None);
    assert_eq!(steps(&fl[0]), json!([["obuntu-restart", "bar"]]));
}

#[test]
fn corrupt_cache_is_set_aside_and_can_be_put_back() {
    let f = Fx::new();
    let r = Rules(&f);
    let home = f.path("home");
    std::fs::create_dir_all(home.join(".cache/demoapp")).unwrap();
    std::fs::write(home.join(".cache/demoapp/db"), "x").unwrap();
    let p = r.prob(cd().name("demoapp").exe("/opt/demoapp/bin/demoapp").build(), &no_runner);
    let run = fake_runner(&[("journalctl", "demoapp[1]: sqlite error: database disk image is malformed\n")]);
    let (fl, _) = r.fx(&p, &run, None, Some(&home), Some(1000.0));
    let fix = fl.iter().find(|x| gs(x, "rule") == "clear-cache").unwrap();
    assert_eq!(fix["steps"][0].as_array().unwrap()[..2], [json!("mv"), json!("--")]);
    assert_eq!(fix["reversible"], true);
    let exec = |s: &[String]| fixes::exec(s);
    assert!(fixes::apply(fix, false, &exec).is_err());
    assert!(home.join(".cache/demoapp").exists()); // nothing happened without approval
    assert!(fixes::apply(fix, true, &exec).unwrap().ok);
    assert!(!home.join(".cache/demoapp").exists());
    assert!(home.join(".cache/demoapp.obuntu-doctor-1000/db").exists()); // moved, not deleted
    for s in fixes::undo_steps(Some(&fix["undo"])).unwrap() {
        assert_eq!(fixes::exec(&s).0, 0);
    }
    assert!(home.join(".cache/demoapp/db").exists());
}

#[test]
fn a_symlinked_cache_is_left_alone() {
    let f = Fx::new();
    let r = Rules(&f);
    let home = f.path("home");
    std::fs::create_dir_all(home.join(".cache")).unwrap();
    std::fs::create_dir_all(home.join("real")).unwrap();
    std::os::unix::fs::symlink(home.join("real"), home.join(".cache/demoapp")).unwrap();
    let p = r.prob(cd().name("demoapp").exe("/opt/demoapp/bin/demoapp").build(), &no_runner);
    let (fl, _) = r.fx(&p, &fake_runner(&[("journalctl", "database disk image is malformed")]), None, Some(&home), None);
    assert!(fl.iter().all(|x| gs(x, "rule") != "clear-cache"));
}

#[test]
fn broken_package_is_reinstalled() {
    let f = Fx::new();
    let r = Rules(&f);
    let seen = fake_runner(&[("dpkg -S", "oddpkg: /usr/bin/odd\n")]);
    let mut p = r.prob(cd().name("odd").exe("/usr/bin/odd").cmd("/usr/bin/odd").build(), &seen);
    let run = fake_runner(&[("dpkg --verify", "missing     /usr/lib/odd/libodd.so\n"), ("dpkg -S", "oddpkg: /usr/bin/odd\n")]);
    p["origin"]["package"] = json!("oddpkg");
    let (fl, _) = r.fx(&p, &run, None, None, None);
    let fx = fl.iter().find(|x| gs(x, "rule") == "reinstall-package").unwrap();
    assert_eq!(steps(fx), json!([["pkexec", "apt-get", "install", "--reinstall", "-y", "--", "oddpkg"]]));
    // a conffile change alone is normal
    let r2 = fake_runner(&[("dpkg --verify", "??5??????  c /etc/odd.conf\n")]);
    assert!(r.fx(&p, &r2, None, None, None).0.iter().all(|x| gs(x, "rule") != "reinstall-package"));
}

#[test]
fn missing_library_in_the_log_suggests_reinstall() {
    let f = Fx::new();
    let r = Rules(&f);
    let mut p = r.prob(cd().name("odd").exe("/usr/bin/odd").cmd("/usr/bin/odd").build(), &no_runner);
    p["origin"]["package"] = json!("oddpkg");
    let run = fake_runner(&[("journalctl", "odd: error while loading shared libraries: libodd.so.1: cannot open shared object file")]);
    let (fl, _) = r.fx(&p, &run, None, None, None);
    assert!(fl.iter().any(|x| gs(x, "rule") == "reinstall-package"));
}

#[test]
fn recent_update_offers_a_rollback_of_that_package_and_the_snapshot() {
    let f = Fx::new();
    let r = Rules(&f);
    let hist = f.path("history.log");
    let when = util::strftime("%Y-%m-%d  %H:%M:%S", util::now() - 3600.0);
    std::fs::write(&hist, format!("Start-Date: {when}\nCommandline: apt upgrade\nUpgrade: oddpkg:amd64 (1.0, 2.0), other:amd64 (3, 4)\nEnd-Date: {when}\n\n")).unwrap();
    let mut p = r.prob(cd().name("odd").exe("/usr/bin/odd").cmd("/usr/bin/odd").build(), &no_runner);
    p["origin"]["package"] = json!("oddpkg");
    p["first_seen"] = json!(util::now());
    let snap = format!(
        "  # | Type   | Pre # | Date | User | Cleanup | Description | Userdata\n----+--------+-------+------+------+---------+-------------+---------\n  7 | single |       | {} | root | number | before update |\n",
        util::strftime("%Y-%m-%d %H:%M:%S", util::now() - 7200.0)
    );
    let run = fake_runner(&[("apt-cache policy", "oddpkg:\n  Installed: 2.0\n  Version table:\n     2.0 500\n     1.0 500\n"), ("obuntu-recovery os-list", &snap)]);
    let (fl, _) = r.fx(&p, &run, Some(&hist), None, None);
    let by: HashMap<String, &Value> = fl.iter().map(|x| (gs(x, "id").to_string(), x)).collect();
    assert_eq!(steps(by["rollback-package-oddpkg"]), json!([["pkexec", "apt-get", "install", "--allow-downgrades", "-y", "--", "oddpkg=1.0"]]));
    assert_eq!(
        fixes::undo_steps(Some(&by["rollback-package-oddpkg"]["undo"])),
        Some(vec![["pkexec", "apt-get", "install", "--allow-downgrades", "-y", "--", "oddpkg=2.0"].iter().map(|s| s.to_string()).collect()])
    );
    assert_eq!(steps(by["rollback-snapshot"]), json!([["pkexec", "/usr/local/bin/obuntu-recovery", "os-rollback", "7"]]));
    assert_eq!(by["rollback-snapshot"]["risk"], "medium");
}

#[test]
fn old_update_is_not_blamed() {
    let f = Fx::new();
    let r = Rules(&f);
    let hist = f.path("history.log");
    let when = util::strftime("%Y-%m-%d  %H:%M:%S", util::now() - 3600.0);
    std::fs::write(&hist, format!("Start-Date: {when}\nCommandline: apt upgrade\nUpgrade: oddpkg:amd64 (1.0, 2.0)\n\n")).unwrap();
    let mut p = r.prob(cd().name("odd").exe("/usr/bin/odd").cmd("/usr/bin/odd").build(), &no_runner);
    p["origin"]["package"] = json!("oddpkg");
    p["first_seen"] = json!(util::now() + 5.0 * 86400.0);
    let (fl, _) = r.fx(&p, &fake_runner(&[("apt-cache policy", "1.0")]), Some(&hist), None, None);
    assert!(fl.iter().all(|x| !gs(x, "rule").contains("rollback")));
}

#[test]
fn disk_full_is_advice_not_a_command() {
    let f = Fx::new();
    let r = Rules(&f);
    let p = r.prob(unitfail("x.service", false, "exit-code"), &no_runner);
    let (_, ctx) = r.fx(&p, &fake_runner(&[("journalctl", "write failed: No space left on device")]), None, None, None);
    assert!(fixes::advice(&ctx).iter().any(|a| a.contains("disk")));
}

#[test]
fn no_match_no_fix() {
    let f = Fx::new();
    let r = Rules(&f);
    let p = r.prob(cd().name("calc").exe("/opt/calc/calc").cmd("/opt/calc/calc").build(), &no_runner);
    assert!(r.fx(&p, &no_runner, None, None, None).0.is_empty());
}

#[test]
fn apply_stops_at_the_first_failing_step_and_reports_it() {
    let fix = json!({"steps": [["a"], ["b"], ["c"]]});
    let seen = RefCell::new(vec![]);
    let run = |s: &[String]| {
        seen.borrow_mut().push(s[0].clone());
        if s[0] == "b" { (1, "boom".to_string()) } else { (0, "ok".to_string()) }
    };
    let res = fixes::apply(&fix, true, &run).unwrap();
    assert_eq!((res.ok, seen.borrow().clone()), (false, vec!["a".to_string(), "b".to_string()]));
}

#[test]
fn undo_is_rebuilt_from_typed_fields_only() {
    assert!(fixes::undo_steps(Some(&json!({"type": "shell", "cmd": "rm -rf /"}))).is_none());
    assert!(fixes::undo_steps(Some(&json!({"type": "apt", "pkg": "x; rm", "version": "1"}))).is_none());
    assert!(fixes::undo_steps(Some(&json!({"type": "apt-remove", "pkg": "cpio; id"}))).is_none());
    assert!(fixes::undo_steps(Some(&json!({"type": "path-perms", "path": "/etc/shadow", "owner": "0:0", "mode": "0755"}))).is_none());
    assert!(fixes::undo_steps(Some(&json!({"type": "path-perms", "path": "/", "owner": "0:0; id", "mode": "0755"}))).is_none());
    assert!(fixes::undo_steps(Some(&json!({"type": "path-perms", "path": "/", "owner": "0:0", "mode": "777; id"}))).is_none());
    assert!(fixes::undo_steps(None).is_none());
}

#[test]
fn dracut_shutdown_missing_cpio_proposes_reversible_fix() {
    let f = Fx::new();
    let r = Rules(&f);
    let p = r.prob(unitfail("dracut-shutdown.service", false, "exit-code"), &no_runner);
    let run_missing = fake_runner(&[
        ("systemctl show", "LoadState=loaded\nActiveState=failed\nResult=exit-code\n"),
        (
            "journalctl",
            "dracut-initramfs-restore[912]: Unpacking of /boot/initrd.img-6.19.0-14-generic to /run/initramfs failed\n",
        ),
        ("dpkg-query -W -f=${Status} cpio", ""),
    ]);
    let (fl, _) = r.fx(&p, &run_missing, None, None, None);
    assert_eq!(gs(&fl[0], "id"), "dracut-missing-cpio");
    assert_eq!(fl[0]["root"], true);
    assert_eq!(fl[0]["reversible"], true);
    let why = gs(&fl[0], "why");
    assert!(why.contains("3cpio") && why.contains("dracut-core") && why.contains("/usr/bin/cpio"), "{why}");
    assert_eq!(steps(&fl[0]), json!([["pkexec", "apt-get", "install", "-y", "--", "cpio"]]));
    assert_eq!(
        fixes::undo_steps(Some(&fl[0]["undo"])),
        Some(vec![["pkexec", "apt-get", "remove", "-y", "--", "cpio"].iter().map(|s| s.to_string()).collect()])
    );
    let ran: RefCell<Vec<Vec<String>>> = RefCell::new(vec![]);
    let exec = |s: &[String]| {
        ran.borrow_mut().push(s.to_vec());
        (0, "ok".to_string())
    };
    assert!(fixes::apply(&fl[0], false, &exec).is_err());
    assert!(ran.borrow().is_empty());
    assert!(fixes::apply(&fl[0], true, &exec).unwrap().ok);
    assert_eq!(*ran.borrow(), [["pkexec", "apt-get", "install", "-y", "--", "cpio"]]);

    // When cpio is already installed, do not propose installing it again
    let run_installed = fake_runner(&[
        ("systemctl show", "LoadState=loaded\nActiveState=failed\nResult=exit-code\n"),
        (
            "journalctl",
            "dracut-initramfs-restore[912]: Unpacking of /boot/initrd.img-6.19.0-14-generic to /run/initramfs failed\n",
        ),
        ("dpkg-query -W -f=${Status} cpio", "install ok installed\n"),
    ]);
    let (fl_installed, _) = r.fx(&p, &run_installed, None, None, None);
    assert!(fl_installed.iter().all(|x| gs(x, "rule") != "dracut-missing-cpio"));

    // Unrelated dracut-shutdown error does not trigger the missing-cpio rule
    let run_other = fake_runner(&[
        ("systemctl show", "LoadState=loaded\n"),
        ("journalctl", "dracut-shutdown.service: some other failure\n"),
    ]);
    let (fl_other, _) = r.fx(&p, &run_other, None, None, None);
    assert!(fl_other.iter().all(|x| gs(x, "rule") != "dracut-missing-cpio"));
}

#[test]
fn finalrd_unsafe_root_transition_proposes_reversible_fix() {
    let f = Fx::new();
    let r = Rules(&f);
    let p = r.prob(unitfail("finalrd.service", false, "exit-code"), &no_runner);
    let run_drifted = fake_runner(&[
        ("systemctl show", "LoadState=loaded\nActiveState=failed\nResult=exit-code\n"),
        (
            "journalctl",
            "systemd[1]: finalrd.service: Detected unsafe path transition / (owned by 1000) -> /run (owned by 0) during canonicalization of /run.\n",
        ),
        ("stat -c %u:%g %a /", "1000:1000 775\n"),
    ]);
    let (fl, _) = r.fx(&p, &run_drifted, None, None, None);
    assert_eq!(gs(&fl[0], "id"), "finalrd-root-perms");
    assert_eq!(fl[0]["root"], true);
    assert_eq!(fl[0]["reversible"], true);
    assert_eq!(steps(&fl[0]), json!([["pkexec", "bash", "-c", "chown root:root / && chmod 0755 /"]]));
    assert_eq!(
        fixes::undo_steps(Some(&fl[0]["undo"])),
        Some(vec![["pkexec", "bash", "-c", "chown \"$1\" / && chmod \"$2\" /", "_", "1000:1000", "0775"].iter().map(|s| s.to_string()).collect()])
    );
    let ran: RefCell<Vec<Vec<String>>> = RefCell::new(vec![]);
    let exec = |s: &[String]| {
        ran.borrow_mut().push(s.to_vec());
        (0, "ok".to_string())
    };
    assert!(fixes::apply(&fl[0], false, &exec).is_err());
    assert!(ran.borrow().is_empty());
    assert!(fixes::apply(&fl[0], true, &exec).unwrap().ok);
    assert_eq!(*ran.borrow(), [["pkexec", "bash", "-c", "chown root:root / && chmod 0755 /"]]);

    // When / already has root:root 0755, do not offer the fix
    let run_healthy = fake_runner(&[
        ("systemctl show", "LoadState=loaded\n"),
        ("journalctl", "finalrd.service: Detected unsafe path transition / (owned by 1000) -> /run\n"),
        ("stat -c %u:%g %a /", "0:0 755\n"),
    ]);
    let (fl_healthy, _) = r.fx(&p, &run_healthy, None, None, None);
    assert!(fl_healthy.iter().all(|x| gs(x, "rule") != "finalrd-root-perms"));

    // Non-root unsafe path transition (e.g. /var/tmp) must not trigger root fix
    let run_non_root = fake_runner(&[
        ("systemctl show", "LoadState=loaded\n"),
        ("journalctl", "finalrd.service: Detected unsafe path transition /var/tmp (owned by 1000) -> /var/tmp/x\n"),
        ("stat -c %u:%g %a /", "1000:1000 775\n"),
    ]);
    let (fl_non_root, _) = r.fx(&p, &run_non_root, None, None, None);
    assert!(fl_non_root.iter().all(|x| gs(x, "rule") != "finalrd-root-perms"));
}

#[test]
fn describe_quotes_like_a_shell_would() {
    let fx = json!({"steps": [["pkexec", "bash", "-c", "systemctl restart \"$1\"", "_", "a b"], ["mv", "--", "/x/it's"]]});
    assert_eq!(fixes::describe(&fx), "pkexec bash -c 'systemctl restart \"$1\"' _ 'a b'\nmv -- '/x/it'\\''s'");
}

#[test]
fn snapshots_parse_in_the_formats_snapper_prints() {
    let t = "  # | Type | Pre # | Date | User\n 0 | single | | now | root\n 3 | single | | Wed 16 Dec 2026 10:15:00 AM UTC | root\n 4 | pre | | 2026-12-16 11:00:00 | root\n";
    let s = fixes::parse_snapshots(t);
    assert_eq!(s.iter().map(|x| x.id).collect::<Vec<_>>(), [3, 4]);
    assert!(s.iter().all(|x| x.ts > 0.0));
}

// ------------------------------------------------------------------------------------------ ContextTests

const COREDUMPCTL: &str = "           PID: 4242 (obuntu-widget)
        Signal: 11 (SEGV)
    Executable: /usr/local/bin/obuntu-widget
  Command Line: /usr/bin/python3 /usr/local/bin/obuntu-widget serve
       Message: Process 4242 dumped core.
                Stack trace of thread 4242:
                #0  0x00007f1 libwidget.so (libwidget.so + 0x1234)
                #1  0x00007f2 main (obuntu-widget + 0x55)
                Stack trace of thread 4243:
                #0  0x00007f3 other (x + 0x1)
";

#[test]
fn backtrace_summary() {
    let bt = context::backtrace("4242", &fake_runner(&[("coredumpctl info", COREDUMPCTL)]));
    assert!(bt.contains("Signal: 11 (SEGV)"));
    assert!(bt.contains("#1  0x00007f2 main"));
    assert!(!bt.contains("other (x")); // the first thread only
    assert_eq!(context::backtrace("4242; rm", &no_runner), "");
}

#[test]
fn context_has_sections_and_is_redacted_and_capped() {
    let f = Fx::new();
    f.feed(&[coredump()]);
    let mut p = f.first();
    p["evidence"]["message"] = json!(format!("{DIRTY}\n{}", "x".repeat(30000)));
    let run = fake_runner(&[("coredumpctl info", COREDUMPCTL), ("uname", "7.0.0-test\n"), ("journalctl", "log line zyxqa-user\n")]);
    let ctx = build_context(&p, &run, &f.none(), &f.none(), None);
    let text = context::render(&ctx.sections);
    for s in SECRETS {
        assert!(!text.contains(s), "{s}");
    }
    let names: Vec<&str> = ctx.sections.iter().map(|s| s.name.as_str()).collect();
    for want in ["Problem", "What was recorded", "Backtrace (top frames)", "Recent log", "Versions"] {
        assert!(names.contains(&want), "{want}");
    }
    assert!(ctx.sections.iter().map(|s| util::clen(&s.text)).sum::<usize>() <= context::CAP_TOTAL + 50);
}

#[test]
fn recent_changes_parse() {
    let f = Fx::new();
    let h = f.path("h.log");
    let d = util::strftime("%Y-%m-%d  %H:%M:%S", util::now() - 600.0);
    std::fs::write(&h, format!("Start-Date: {d}\nCommandline: apt-get install -y foo\nInstall: foo:amd64 (1.2, automatic)\nUpgrade: bar:amd64 (1, 2)\n\nStart-Date: 2001-01-01  00:00:00\nCommandline: old\n\n")).unwrap();
    let ch = context::recent_changes(&h, None, context::RECENT_DAYS);
    assert_eq!(ch.len(), 1);
    assert_eq!((ch[0].upgraded[0].pkg.as_str(), ch[0].upgraded[0].old.as_str(), ch[0].upgraded[0].new.as_str()), ("bar", "1", "2"));
    assert_eq!(ch[0].installed, ["foo"]);
}

// ------------------------------------------------------------------------------------------ DiagnoseAndAiTests

struct Diag {
    f: Fx,
    p: Value,
}

fn diag_fixture() -> Diag {
    let f = Fx::new();
    f.feed(&[unitfail("obuntu-demo.service", true, "exit-code")]);
    let p = f.first();
    let run = fake_runner(&[("systemctl --user show", "LoadState=loaded\n"), ("journalctl", "demo: Traceback ... ValueError\n")]);
    let none = f.none();
    let o = diagnose::Opts { history: &none, release: &none, home: None, now: None };
    diagnose::diagnose(&p, &f.store, &run, &o);
    let p = f.store.get(gs(&p, "id")).unwrap();
    Diag { f, p }
}

fn route(local: bool, provider: &str) -> Value {
    json!({"ok": true, "local": local, "provider": provider, "model": "m", "note": if local { "Stays on this computer" } else { "Leaves this computer" }})
}

#[test]
fn diagnose_keeps_fixes_and_changes_nothing_else() {
    let d = diag_fixture();
    assert_eq!(gs(&d.p, "status"), "diagnosed");
    assert_eq!(d.p["diagnosis"]["rules"], json!(["restart-unit"]));
}

#[test]
fn local_ai_runs_without_asking_but_cloud_needs_consent() {
    let d = diag_fixture();
    let ai = FakeAi::with(route(true, "ollama"), "It crashed on a bad value.");
    let r = diagnose::ai_explain(&d.p, &d.f.store, &ai, false, None);
    assert!(r["ok"] == true && r["local"] == true);
    assert_eq!(ai.calls.borrow()[0].1, "ollama");
    *ai.route.borrow_mut() = route(false, "openai");
    let blocked = diagnose::ai_explain(&d.p, &d.f.store, &ai, false, None);
    assert!(blocked["needs_consent"] == true && blocked["ok"] == false);
    assert_eq!(ai.calls.borrow().len(), 1); // nothing was sent
    let ok = diagnose::ai_explain(&d.p, &d.f.store, &ai, true, None);
    assert_eq!(ok["ok"], true);
    assert!(gs(&d.f.store.get(gs(&d.p, "id")).unwrap()["diagnosis"]["ai"], "answer").contains("bad value"));
}

#[test]
fn edited_preview_text_is_redacted_again() {
    let d = diag_fixture();
    let ai = FakeAi::with(route(true, "p"), "ok");
    diagnose::ai_explain(&d.p, &d.f.store, &ai, false, Some("my token ghp_A1b2C3d4E5f6G7h8I9j0K1l2M3n4 and password=hunter2zyxqa"));
    let sent = ai.calls.borrow()[0].0.clone();
    assert!(!sent.contains("ghp_A1b2"));
    assert!(!sent.contains("hunter2zyxqa"));
}

#[test]
fn no_ai_ready_says_so() {
    let d = diag_fixture();
    let ai = FakeAi::with(json!({"ok": false, "local": true, "note": "No AI is ready."}), "x");
    assert_eq!(diagnose::ai_explain(&d.p, &d.f.store, &ai, false, None)["ok"], false);
}

#[test]
fn the_ai_preview_shows_what_would_be_sent_and_where() {
    let d = diag_fixture();
    let ai = FakeAi::with(route(true, "ollama"), "x");
    let pv = diagnose::ai_preview(&d.p["diagnosis"]["context"], &ai);
    assert!(gs(&pv, "text").contains("## Problem") && gs(&pv, "text").contains("Question:"));
    assert_eq!(pv["route"]["provider"], "ollama");
    assert_eq!(pv["bytes"].as_u64().unwrap() as usize, gs(&pv, "text").len());
}

// ------------------------------------------------------------------------------------------ ReportTests

struct Rep {
    f: Fx,
    p: Value,
    src: PathBuf,
}

const SCRIPT: &str = "#!/usr/bin/env python3\nimport sys\n\ndef main():\n    return int(sys.argv[1])\n\nmain()\n";

fn rep_run() -> impl Fn(&[&str]) -> String {
    fake_runner(&[("uname", "7.0-test\n"), ("journalctl", "Traceback (most recent call last):\n  File \"/usr/local/bin/obuntu-widget\", line 5, in main\nIndexError: list index out of range\n")])
}

fn rep_fixture() -> Rep {
    let f = Fx::new();
    let src = f.path("root");
    std::fs::create_dir_all(src.join("usr/local/bin")).unwrap();
    std::fs::write(src.join("usr/local/bin/obuntu-widget"), SCRIPT).unwrap();
    let mut e = cd().name("obuntu-widget").build();
    e.insert("COREDUMP_CMDLINE".into(), "/usr/bin/python3 /usr/local/bin/obuntu-widget serve".into());
    f.feed(&[e]);
    let p = f.first();
    assert_eq!(gs(&p["origin"], "origin"), "obuntu");
    let none = f.none();
    let o = diagnose::Opts { history: &none, release: &none, home: None, now: None };
    diagnose::diagnose(&p, &f.store, &rep_run(), &o);
    let p = f.store.get(gs(&p, "id")).unwrap();
    Rep { f, p, src }
}

#[test]
fn issue_draft_has_everything_and_nothing_private() {
    let mut r = rep_fixture();
    r.p["evidence"]["message"] = json!(DIRTY);
    let d = report::draft_issue(&r.p, None);
    for h in ["## Summary", "## Steps to reproduce", "## Expected", "## Actual", "## Versions", "## Logs (redacted)"] {
        assert!(gs(&d, "body").contains(h), "{h}");
    }
    assert_eq!(d["repo"], "obuntu-os/obuntu");
    assert!(gs(&d, "title").contains("obuntu-widget"));
    assert!(gs(&d, "body").contains("Start `/usr/bin/python3 /usr/local/bin/obuntu-widget serve`"));
    for s in SECRETS {
        assert!(!format!("{}{}", gs(&d, "title"), gs(&d, "body")).contains(s), "{s}");
    }
}

#[test]
fn third_party_gets_an_upstream_draft_not_an_obuntu_issue() {
    let r = rep_fixture();
    let run = fake_runner(&[("dpkg -S", "firefox: /usr/bin/firefox\n"), ("dpkg-query", "firefox\thttps://www.mozilla.org\tUbuntu Mozilla Team <x@y>\n")]);
    r.f.feed_run(&[cd().name("firefox").exe("/usr/bin/firefox").cmd("/usr/bin/firefox").build()], &run);
    let p = r.f.store.all().into_iter().find(|x| gs(x, "subject") == "firefox").unwrap();
    assert_eq!(gs(&p["origin"], "origin"), "third-party");
    let d = report::draft_upstream(&p, &run, None);
    assert_eq!(d["repo"], "");
    assert!(gs(&d["target"], "url").contains("launchpad.net/ubuntu/+source/firefox/+filebug"));
    let none_exec = |_: &[String]| (0, String::new());
    let posts: Posts = Default::default();
    let spawned: Spawned = Default::default();
    let (code, out, _) = r.f.cli_with(&["report", gs(&p, "id"), "--json"], &run, &none_exec, &FakeAi::default(), delivery(&posts, &spawned, Ok(200)), "");
    assert_eq!(code, 0);
    assert_eq!(j(&out)["origin"], "third-party");
}

#[test]
fn bundle_has_the_lot_and_is_redacted() {
    let mut r = rep_fixture();
    r.p["evidence"]["message"] = json!(DIRTY);
    let b = report::bundle(&r.p, None, None);
    for h in ["# Obuntu Doctor report", "## Recent log", "## Versions", "obuntu-widget"] {
        assert!(b.contains(h), "{h}");
    }
    assert!(!b.contains("zyxqa-user"));
    assert!(!b.contains("203.0.113.77"));
}

const GOOD_PATCH: &str = "--- a/overlay/usr/local/bin/obuntu-widget\n+++ b/overlay/usr/local/bin/obuntu-widget\n@@ -4,2 +4,2 @@\n def main():\n-    return int(sys.argv[1])\n+    return int(sys.argv[1]) if len(sys.argv) > 1 else 0\n";

#[test]
fn validate_patch() {
    let good = GOOD_PATCH;
    assert!(report::validate_patch(good).0);
    let many: String = (0..100).map(|i| format!("+line{i}\n")).collect();
    for bad in [
        good.replace("overlay/usr", "etc/passwd/usr"),
        good.replace("overlay/usr/local/bin", "overlay/../../etc"),
        good.replace("--- a/overlay/usr/local/bin/obuntu-widget", "--- /dev/null"),
        format!("{many}{good}"),
        format!("GIT binary patch\n{good}"),
        String::new(),
    ] {
        assert!(!report::validate_patch(&bad).0, "{}", &bad[..bad.len().min(40)]);
    }
}

const GOOD_AI: &str = "--- a/overlay/usr/local/bin/obuntu-widget\n+++ b/overlay/usr/local/bin/obuntu-widget\n@@ -3,5 +3,5 @@\n \n def main():\n-    return int(sys.argv[1])\n+    return int(sys.argv[1]) if len(sys.argv) > 1 else 0\n \n main()\n";

fn good_answer(over: &[(&str, Value)]) -> String {
    let mut m = json!({"confidence": "high", "explanation": "Guard the missing argument.", "patch": GOOD_AI});
    for (k, v) in over {
        m[k] = v.clone();
    }
    m.to_string()
}

fn ai_for_patch(r: &Rep, answer: &str, local: bool) -> Value {
    let ai = FakeAi::with(json!({"ok": true, "local": local, "provider": "p", "model": "m", "note": "n"}), answer);
    report::ai_patch(&r.p, &ai, false, Some(&r.src))
}

#[test]
fn confident_small_patch_that_applies_becomes_a_pr_draft() {
    if !have_git() {
        return;
    }
    let r = rep_fixture();
    let res = ai_for_patch(&r, &good_answer(&[]), true);
    assert_eq!(res["ok"], true, "{res}");
    let pr = report::draft_pr(&r.p, &res, &report::draft_issue(&r.p, None));
    assert_eq!(pr["files"], json!(["overlay/usr/local/bin/obuntu-widget"]));
    assert!(gs(&pr, "branch").starts_with("doctor/"));
}

#[test]
fn unsure_or_bad_patches_are_dropped() {
    if !have_git() {
        return;
    }
    let r = rep_fixture();
    assert_eq!(ai_for_patch(&r, &good_answer(&[("confidence", json!("medium"))]), true)["ok"], false);
    assert_eq!(ai_for_patch(&r, "I think maybe", true)["ok"], false);
    assert_eq!(ai_for_patch(&r, &good_answer(&[("patch", json!(GOOD_AI.replace("return int", "return str")))]), true)["ok"], false); // does not apply
    assert_eq!(ai_for_patch(&r, &good_answer(&[("patch", json!(GOOD_AI.replace("a/overlay/usr/local/bin", "a/scripts")))]), true)["ok"], false);
    let cloud = ai_for_patch(&r, &good_answer(&[]), false);
    assert!(cloud["needs_consent"] == true && cloud["ok"] == false);
}

#[test]
fn third_party_never_gets_a_patch() {
    let mut r = rep_fixture();
    r.p["origin"]["origin"] = json!("third-party");
    assert_eq!(ai_for_patch(&r, &good_answer(&[]), true)["ok"], false);
}

// ---- sending, with a fake gh and local git only

fn fake_gh(f: &Fx) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let bindir = f.path("bin");
    std::fs::create_dir_all(&bindir).unwrap();
    let log = f.path("gh.log");
    let gh = bindir.join("gh");
    std::fs::write(
        &gh,
        format!(
            "#!/usr/bin/env bash\necho \"$*\" >> '{log}'\ncase \"$1 $2\" in\n  \"auth status\") exit 0;;\n  \"api user\") echo tester;;\n  \"repo fork\") exit 0;;\n  \"issue create\") for a in \"$@\"; do [[ \"$prev\" == --body-file ]] && cp \"$a\" '{tmp}/issue-body.md'; prev=\"$a\"; done; echo https://github.com/obuntu-os/obuntu/issues/999;;\n  \"pr create\") echo https://github.com/obuntu-os/obuntu/pull/998;;\n  *) exit 1;;\nesac\n",
            log = log.display(),
            tmp = f.tmp.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    (bindir, log)
}

/// The patch checks and the fake-fork test drive a real `git`; skip them on a machine that has none.
fn have_git() -> bool {
    util::run_full(&["git", "--version"], Duration::from_secs(10), None, None, &[]).is_ok()
}

fn git(dir: &Path, args: &[&str], env: &[(String, String)]) {
    let r = util::run_full(&[&["git"], args].concat(), Duration::from_secs(30), None, Some(dir), env).unwrap();
    assert_eq!(r.code, 0, "git {args:?}: {}", r.stderr);
}

fn hub(f: &Fx) -> (PathBuf, Vec<(String, String)>) {
    let hub = f.path("hub");
    let env: Vec<(String, String)> = [("GIT_AUTHOR_NAME", "t"), ("GIT_AUTHOR_EMAIL", "t@example.invalid"), ("GIT_COMMITTER_NAME", "t"), ("GIT_COMMITTER_EMAIL", "t@example.invalid")]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let up = hub.join("obuntu-os/obuntu.git");
    let fork = hub.join("tester/obuntu.git");
    let work = f.path("seed");
    for d in [&up, &fork] {
        std::fs::create_dir_all(d).unwrap();
        git(d, &["init", "-q", "--bare", "."], &env);
    }
    std::fs::create_dir_all(&work).unwrap();
    git(&work, &["init", "-q", "-b", "master", "."], &env);
    std::fs::create_dir_all(work.join("overlay/usr/local/bin")).unwrap();
    std::fs::write(work.join("overlay/usr/local/bin/obuntu-widget"), SCRIPT).unwrap();
    for argv in [vec!["add", "-A"], vec!["commit", "-q", "-m", "seed"], vec!["push", "-q", up.to_str().unwrap(), "master"], vec!["push", "-q", fork.to_str().unwrap(), "master"]] {
        git(&work, &argv, &env);
    }
    git(&up, &["symbolic-ref", "HEAD", "refs/heads/master"], &env);
    (hub, env)
}

fn sandbox_run(bindir: &Path, hub: &Path, env: &[(String, String)]) -> impl Fn(&[&str], Option<&Path>) -> (i32, String) {
    let mut all: Vec<(String, String)> = env.to_vec();
    all.push(("PATH".into(), format!("{}:{}", bindir.display(), std::env::var("PATH").unwrap_or_default())));
    all.push(("GIT_CONFIG_COUNT".into(), "1".into()));
    all.push(("GIT_CONFIG_KEY_0".into(), format!("url.file://{}/.insteadOf", hub.display())));
    all.push(("GIT_CONFIG_VALUE_0".into(), "https://github.com/".into()));
    all.push(("GIT_TERMINAL_PROMPT".into(), "0".into()));
    move |argv: &[&str], cwd: Option<&Path>| match util::run_full(argv, Duration::from_secs(90), None, cwd, &all) {
        Ok(r) => (r.code, format!("{}{}", r.stdout, r.stderr).trim().to_string()),
        Err(_) => (127, format!("{}: not found", argv[0])),
    }
}

fn yes() -> (bool, String) {
    (true, String::new())
}

#[test]
fn issue_is_sent_only_with_the_exact_approved_text() {
    let r = rep_fixture();
    let (bindir, log) = fake_gh(&r.f);
    let d = report::draft_issue(&r.p, None);
    let (title, body, hash) = (gs(&d, "title").to_string(), gs(&d, "body").to_string(), gs(&d, "hash").to_string());
    let run = sandbox_run(&bindir, &r.f.tmp, &[]);
    assert_eq!(report::submit_issue(&title, &body, false, &hash, &run, &yes)["ok"], false);
    assert_eq!(report::submit_issue(&title, &format!("{body}edited after"), true, &hash, &run, &yes)["ok"], false);
    assert!(!log.exists()); // gh was never even called
    let edited = format!("{body}\nExtra: I was opening the panel.\n"); // the owner edited it, then approved THAT text
    let res = report::submit_issue(&title, &edited, true, &report::text_hash(&format!("{title}\n{edited}")), &run, &yes);
    assert_eq!((res["ok"].clone(), gs(&res, "url")), (json!(true), "https://github.com/obuntu-os/obuntu/issues/999"));
    assert!(std::fs::read_to_string(r.f.path("issue-body.md")).unwrap().contains("I was opening the panel"));
    assert!(std::fs::read_to_string(&log).unwrap().contains("issue create -R obuntu-os/obuntu"));
}

#[test]
fn organisation_policy_can_disable_reporting() {
    let r = rep_fixture();
    let (bindir, log) = fake_gh(&r.f);
    let d = report::draft_issue(&r.p, None);
    let run = sandbox_run(&bindir, &r.f.tmp, &[]);
    let managed = json!({"org": "Example Ltd", "ai": {"allow_problem_reports": false}});
    let off = || report::reporting_allowed_from(Some(&managed));
    let res = report::submit_issue(gs(&d, "title"), gs(&d, "body"), true, gs(&d, "hash"), &run, &off);
    assert_eq!(res["ok"], false);
    assert!(gs(&res, "error").contains("Example Ltd"));
    assert!(!log.exists());
    assert!(!report::reporting_allowed_from(Some(&managed)).0);
    assert!(report::reporting_allowed_from(None).0);
    assert!(report::reporting_allowed_from(Some(&json!({"ai": {"allow_problem_reports": true}}))).0);
}

#[test]
fn managed_policy_file_is_read_without_python() {
    let f = Fx::new();
    let p = f.path("ai.json");
    std::fs::write(&p, r#"{"managed": true, "org": "Example Ltd", "ai": {"allow_problem_reports": false}}"#).unwrap();
    let m = report::load_managed(&p);
    assert!(!report::reporting_allowed_from(m.as_ref()).0);
    std::fs::write(&p, r#"{"managed": false, "org": "X", "ai": {"allow_problem_reports": false}}"#).unwrap();
    assert!(report::load_managed(&p).is_none());
    assert!(report::load_managed(&f.path("missing.json")).is_none());
}

#[test]
fn signed_out_github_is_a_clear_message() {
    use std::os::unix::fs::PermissionsExt;
    let r = rep_fixture();
    let (bindir, _) = fake_gh(&r.f);
    std::fs::write(bindir.join("gh"), "#!/usr/bin/env bash\nexit 1\n").unwrap();
    std::fs::set_permissions(bindir.join("gh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let d = report::draft_issue(&r.p, None);
    let run = sandbox_run(&bindir, &r.f.tmp, &[]);
    let res = report::submit_issue(gs(&d, "title"), gs(&d, "body"), true, gs(&d, "hash"), &run, &yes);
    assert!(gs(&res, "error").contains("not signed in"));
}

#[test]
fn pull_request_goes_to_a_fork_branch_as_a_draft() {
    if !have_git() {
        return;
    }
    let r = rep_fixture();
    let (bindir, log) = fake_gh(&r.f);
    let (hub, env) = hub(&r.f);
    let pat = ai_for_patch(&r, &good_answer(&[]), true);
    let pr = report::draft_pr(&r.p, &pat, &report::draft_issue(&r.p, None));
    let run = sandbox_run(&bindir, &hub, &env);
    assert_eq!(report::submit_pr(&pr, true, "wrong", &run, &yes)["ok"], false);
    let res = report::submit_pr(&pr, true, gs(&pr, "hash"), &run, &yes);
    assert_eq!(res["ok"], true, "{res}");
    assert_eq!(gs(&res, "url"), "https://github.com/obuntu-os/obuntu/pull/998");
    let l = std::fs::read_to_string(&log).unwrap();
    assert!(l.contains("--draft"));
    assert!(l.contains("--head tester:doctor/"));
    let fork = hub.join("tester/obuntu.git");
    let out = |dir: &Path, args: &[&str]| util::run_full(&[&["git"], args].concat(), Duration::from_secs(30), None, Some(dir), &[]).unwrap().stdout;
    assert!(out(&fork, &["branch", "--list", gs(&pr, "branch")]).contains(gs(&pr, "branch")));
    let shown = out(&fork, &["show", &format!("{}:overlay/usr/local/bin/obuntu-widget", gs(&pr, "branch"))]);
    assert!(shown.contains("len(sys.argv) > 1"));
    assert_eq!(out(&hub.join("obuntu-os/obuntu.git"), &["branch", "--list", gs(&pr, "branch")]).trim(), ""); // nothing was pushed to the Obuntu repo itself
}

// ------------------------------------------------------------------------------------------ CliTests

#[test]
fn list_show_forget() {
    let f = Fx::new();
    f.feed(&[unitfail("ssh.service", false, "exit-code"), coredump()]);
    let (code, out, _) = f.run_cli(&["list", "--json"]);
    let rows = j(&out);
    assert_eq!((code, rows.as_array().unwrap().len()), (0, 2));
    let pid = gs(&rows[0], "id").to_string();
    assert_eq!(j(&f.run_cli(&["show", &pid, "--json"]).1)["id"], json!(pid));
    assert!(f.run_cli(&["show", &pid, "--markdown"]).1.contains("# Obuntu Doctor report"));
    assert_eq!(f.run_cli(&["forget", &pid]).0, 0);
    assert_eq!(f.run_cli(&["show", &pid]).0, 1);
    assert_eq!(f.run_cli(&["forget", "--all"]).0, 0);
    assert_eq!(j(&f.run_cli(&["list", "--json"]).1), json!([]));
}

#[test]
fn list_text_and_unique_id_prefix() {
    let f = Fx::new();
    assert_eq!(f.run_cli(&["list"]).1, "No problems recorded.\n");
    f.feed(&[unitfail("ssh.service", false, "exit-code")]);
    let p = f.first();
    let out = f.run_cli(&["list"]).1;
    assert_eq!(out, format!("{}  new       x1   third-party ssh failed\n", gs(&p, "id")));
    assert_eq!(f.run_cli(&["show", &gs(&p, "id")[..5], "--json"]).0, 0);
    assert_eq!(f.run_cli(&["show", &gs(&p, "id")[..3]]).0, 1); // too short to be a prefix
}

#[test]
fn fix_runs_only_after_approval_and_marks_it_fixed() {
    let f = Fx::new();
    f.feed(&[unitfail("obuntu-demo.service", true, "exit-code")]);
    let pid = gs(&f.first(), "id").to_string();
    let run = fake_runner(&[("systemctl --user show", "LoadState=loaded\n"), ("systemctl --user is-active", "active\n")]);
    let ran: RefCell<Vec<Vec<String>>> = RefCell::new(vec![]);
    let exec = |s: &[String]| {
        ran.borrow_mut().push(s.to_vec());
        (0, "done".to_string())
    };
    let posts: Posts = Default::default();
    let spawned: Spawned = Default::default();
    let go = |args: &[&str]| f.cli_with(args, &run, &exec, &FakeAi::default(), delivery(&posts, &spawned, Ok(200)), "");
    let (_, out, _) = go(&["fix", &pid, "--json"]);
    assert_eq!(j(&out)[0]["id"], "restart-unit");
    assert!(ran.borrow().is_empty()); // listing runs nothing
    assert_eq!(go(&["fix", &pid, "restart-unit"]).0, 1); // no tty, no --yes: refused
    assert!(ran.borrow().is_empty());
    let (code, out, _) = go(&["fix", &pid, "restart-unit", "--yes", "--json"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(*ran.borrow(), [["systemctl", "--user", "restart", "obuntu-demo.service"]]);
    let p = f.store.get(&pid).unwrap();
    assert_eq!((gs(&p, "status"), p["fixes_applied"].as_array().unwrap().len()), ("fixed", 1));
    assert_eq!(p["fixes_applied"][0]["verified"], "(verified: running again)");
}

#[test]
fn a_fix_that_does_not_bring_the_service_back_is_not_marked_fixed() {
    let f = Fx::new();
    f.feed(&[unitfail("obuntu-demo.service", true, "exit-code")]);
    let pid = gs(&f.first(), "id").to_string();
    let run = fake_runner(&[("systemctl --user show", "LoadState=loaded\n"), ("systemctl --user is-active", "failed\n")]);
    let exec = |_: &[String]| (0, "done".to_string());
    let posts: Posts = Default::default();
    let spawned: Spawned = Default::default();
    let (code, out, _) = f.cli_with(&["fix", &pid, "restart-unit", "--yes", "--json"], &run, &exec, &FakeAi::default(), delivery(&posts, &spawned, Ok(200)), "");
    assert_eq!(code, 1);
    assert_eq!((j(&out)["ok"].clone(), j(&out)["ran"].clone(), j(&out)["verified"].clone()), (json!(false), json!(true), json!(false)));
    assert_ne!(gs(&f.store.get(&pid).unwrap(), "status"), "fixed");
}

#[test]
fn undo_puts_a_reversible_fix_back() {
    let f = Fx::new();
    f.feed(&[unitfail("x.service", false, "exit-code")]);
    let pid = gs(&f.first(), "id").to_string();
    f.store.append(&pid, "fixes_applied", json!({"fix": "clear-cache", "title": "t", "ok": true, "undo": {"type": "move", "from": "/a", "to": "/b"}}));
    let ran: RefCell<Vec<Vec<String>>> = RefCell::new(vec![]);
    let exec = |s: &[String]| {
        ran.borrow_mut().push(s.to_vec());
        (0, String::new())
    };
    let posts: Posts = Default::default();
    let spawned: Spawned = Default::default();
    let go = |args: &[&str]| f.cli_with(args, &no_runner, &exec, &FakeAi::default(), delivery(&posts, &spawned, Ok(200)), "");
    assert_eq!(go(&["undo", &pid, "nope", "--yes"]).0, 1);
    assert_eq!(go(&["undo", &pid, "clear-cache"]).0, 1); // not approved
    assert!(ran.borrow().is_empty());
    let (code, out, _) = go(&["undo", &pid, "clear-cache", "--yes"]);
    assert_eq!((code, out.as_str()), (0, "Undone.\n"));
    assert_eq!(*ran.borrow(), [["mv", "-n", "--", "/a", "/b"]]);
    let p = f.store.get(&pid).unwrap();
    assert_eq!(gs(&p, "status"), "diagnosed");
    assert!(p["fixes_applied"][0]["undone"].is_number());
}

#[test]
fn a_tampered_history_cannot_smuggle_a_command() {
    let f = Fx::new();
    f.feed(&[unitfail("obuntu-demo.service", true, "exit-code")]);
    let pid = gs(&f.first(), "id").to_string();
    let run = fake_runner(&[("systemctl --user show", "LoadState=loaded\n")]);
    let ran: RefCell<Vec<Vec<String>>> = RefCell::new(vec![]);
    let exec = |s: &[String]| {
        ran.borrow_mut().push(s.to_vec());
        (0, String::new())
    };
    let posts: Posts = Default::default();
    let spawned: Spawned = Default::default();
    let go = |args: &[&str]| f.cli_with(args, &run, &exec, &FakeAi::default(), delivery(&posts, &spawned, Ok(200)), "");
    go(&["diagnose", &pid]);
    let mut p = f.store.get(&pid).unwrap();
    p["diagnosis"]["fixes"][0]["steps"] = json!([["rm", "-rf", "/home"]]);
    f.store.update(&pid, vec![("diagnosis", p["diagnosis"].clone())]);
    let (code, _, _) = go(&["fix", &pid, "restart-unit", "--yes"]);
    assert_eq!(code, 1);
    assert!(ran.borrow().is_empty());
}

#[test]
fn record_and_status() {
    let f = Fx::new();
    assert_eq!(f.run_cli(&["record", "--source", "task", "--title", "Backup", "--log", "disk full"]).0, 0);
    let s = j(&f.run_cli(&["status", "--json"]).1);
    assert_eq!((s["problems"].clone(), s["open"].clone(), s["enabled"].clone()), (json!(1), json!(1), json!(true)));
    f.run_cli(&["pause"]);
    assert_eq!(j(&f.run_cli(&["status", "--json"]).1)["enabled"], false);
    assert_eq!(f.run_cli(&["status"]).1, "Obuntu Doctor is paused: 1 open of 1 problems.\n");
    f.run_cli(&["resume"]);
    assert_eq!(j(&f.run_cli(&["status", "--json"]).1)["enabled"], true);
}

#[test]
fn record_prints_the_problem_id_and_groups_repeats() {
    let f = Fx::new();
    let a = f.run_cli(&["record", "--title", "Capture failed", "--body", "no screen", "--component", "/usr/local/bin/obuntu-capture"]).1;
    let b = f.run_cli(&["record", "--title", "Capture failed", "--body", "no screen", "--component", "obuntu-capture"]).1;
    assert_eq!(a, b);
    assert_eq!(f.first()["count"], 2);
    assert_eq!(f.run_cli(&["record", "--source", "bogus"]).0, 2);
    assert_eq!(f.run_cli(&["record", "--code", "x"]).0, 2);
}

#[test]
fn send_needs_approval_and_only_for_obuntu_problems() {
    let f = Fx::new();
    f.feed(&[cd().name("firefox").exe("/usr/bin/firefox").cmd("/usr/bin/firefox").build()]);
    let pid = gs(&f.first(), "id").to_string();
    let (code, _, err) = f.run_cli(&["report", &pid, "--send", "--yes"]);
    assert_eq!(code, 1);
    assert!(err.contains("--upstream"));
}

#[test]
fn report_bundle_writes_a_private_file() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fx::new();
    f.feed(&[coredump()]);
    let pid = gs(&f.first(), "id").to_string();
    let out = f.path("bundle.md");
    let (code, stdout, _) = f.run_cli(&["report", &pid, "--bundle", "--out", out.to_str().unwrap()]);
    assert_eq!((code, stdout.trim()), (0, out.to_str().unwrap()));
    assert!(std::fs::read_to_string(&out).unwrap().contains("# Obuntu Doctor report"));
    assert_eq!(std::fs::metadata(&out).unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn diagnose_text_lists_fixes_and_ai_goes_through_the_bridge() {
    let f = Fx::new();
    f.feed(&[unitfail("obuntu-demo.service", true, "exit-code")]);
    let pid = gs(&f.first(), "id").to_string();
    let run = fake_runner(&[("systemctl --user show", "LoadState=loaded\n")]);
    let ai = FakeAi::with(route(true, "ollama"), "Probably a bad value.");
    let exec = |_: &[String]| (0, String::new());
    let posts: Posts = Default::default();
    let spawned: Spawned = Default::default();
    let (code, out, _) = f.cli_with(&["diagnose", &pid, "--ai"], &run, &exec, &ai, delivery(&posts, &spawned, Ok(200)), "");
    assert_eq!(code, 0);
    assert!(out.contains("Fix restart-unit: Restart obuntu-demo\n") && out.contains("runs: systemctl --user restart obuntu-demo.service"), "{out}");
    assert!(out.contains("AI: Probably a bad value."));
    let (_, json_out, _) = f.cli_with(&["diagnose", &pid, "--preview", "--json"], &run, &exec, &ai, delivery(&posts, &spawned, Ok(200)), "");
    let v = j(&json_out);
    assert_eq!(v["ai_preview"]["route"]["provider"], "ollama");
    assert!(v.get("ai").is_none());
    assert_eq!(ai.calls.borrow().len(), 1); // the preview asked nothing
}

#[test]
fn bad_arguments_are_usage_errors_and_help_and_version_work() {
    let f = Fx::new();
    assert_eq!(f.run_cli(&["--version"]).1, format!("obuntu-doctor {}\n", env!("CARGO_PKG_VERSION")));
    let (code, out, _) = f.run_cli(&["--help"]);
    assert_eq!(code, 0);
    assert!(out.starts_with("obuntu-doctor: notices problems"));
    assert_eq!(f.run_cli(&[]).0, 2);
    assert_eq!(f.run_cli(&["nope"]).0, 2);
    assert_eq!(f.run_cli(&["list", "--nope"]).0, 2);
    assert_eq!(f.run_cli(&["list", "extra"]).0, 2);
    assert_eq!(f.run_cli(&["forget"]).0, 2);
    // argparse conveniences: --opt=value and unique abbreviations
    assert_eq!(f.run_cli(&["record", "--source=task", "--title=Backup"]).0, 0);
    assert_eq!(f.run_cli(&["status", "--js"]).0, 0);
}

// ------------------------------------------------------------------------------------------ HookTests

struct Hk {
    f: Fx,
}

impl Hk {
    fn write_hooks(&self, cfg: Value) {
        hooks::save_hooks(&self.f.store.paths.hooks, &cfg).unwrap();
    }
}

#[test]
fn absent_hooks_config_sends_nothing() {
    let f = Fx::new();
    let posts: Posts = Default::default();
    let spawned: Spawned = Default::default();
    let ev = events::event_from_journal(&cd().name("obuntu-bar").exe("/usr/local/bin/obuntu-bar").build(), &sys_env(&no_runner, true)).unwrap();
    let (p, is_new) = f.store.record(&ev, None);
    let res = hooks::dispatch(&p, is_new, &f.store, None, &delivery(&posts, &spawned, Ok(200)));
    assert!(res.is_empty());
    assert!(posts.lock().unwrap().is_empty());
    assert!(spawned.lock().unwrap().is_empty());
    assert!(!f.store.paths.hooks.exists()); // offline by default: nothing is even created
}

#[test]
fn zero_pii_payload_hmac_and_milestone_throttling() {
    use std::os::unix::fs::PermissionsExt;
    let h = Hk { f: Fx::new() };
    h.write_hooks(json!({
        "webhooks": [{"name": "watcher", "url": "https://example.invalid/hooks/secret-token-12345", "enabled": true,
                      "min_repeat_delta": 10, "min_repeat_seconds": 1800, "secret": "top-secret-hmac-key"}],
        "commands": [],
    }));
    assert_eq!(std::fs::metadata(&h.f.store.paths.hooks).unwrap().permissions().mode() & 0o777, 0o600);

    let (posts, spawned): (Posts, Spawned) = Default::default();
    let d = delivery(&posts, &spawned, Ok(200));
    let ev = events::event_from_journal(
        &cd().name("mysecretapp").exe("/home/alice/bin/mysecretapp").cmd("/home/alice/bin/mysecretapp --token=SECRET999").build(),
        &sys_env(&no_runner, true),
    )
    .unwrap();
    let store = &h.f.store;
    let (p1, new1) = store.record(&ev, Some(1000.0));
    hooks::dispatch(&p1, new1, store, Some(1000.0), &d);
    assert_eq!(posts.lock().unwrap().len(), 1);
    let (url, headers, body) = posts.lock().unwrap()[0].clone();
    assert_eq!(url, "https://example.invalid/hooks/secret-token-12345");
    let pay = j(std::str::from_utf8(&body).unwrap());
    assert_eq!(pay["event"], "problem.new");
    let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<std::collections::BTreeSet<_>>();
    assert_eq!(keys(&pay), ["event", "event_id", "problem"].iter().map(|s| s.to_string()).collect());
    assert_eq!(keys(&pay["problem"]), ["count", "id", "kind", "origin"].iter().map(|s| s.to_string()).collect());
    let raw = String::from_utf8(body.clone()).unwrap();
    for forbidden in ["mysecretapp", "alice", "SECRET999", "title", "evidence", "command line"] {
        assert!(!raw.contains(forbidden), "{forbidden} in {raw}");
    }
    assert_eq!(pay["event_id"], json!(format!("{}:1:1000", gs(&p1, "id"))));
    // HMAC signature over the exact UTF-8 body
    assert_eq!(header(&headers, "x-obuntu-doctor-signature"), Some(hooks::sign_body("top-secret-hmac-key", &body).as_str()));
    assert_eq!(header(&headers, "content-type"), Some("application/json"));

    // Repeat #2 (delta 1, time +60s): suppressed
    let (p2, new2) = store.record(&ev, Some(1060.0));
    hooks::dispatch(&p2, new2, store, Some(1060.0), &d);
    assert_eq!(posts.lock().unwrap().len(), 1);

    // Repeat +10 counts too soon (+300s < 1800s): suppressed
    let mut burst = ev.clone();
    burst["count"] = json!(9);
    let (p11, new11) = store.record(&burst, Some(1300.0));
    hooks::dispatch(&p11, new11, store, Some(1300.0), &d);
    assert_eq!(posts.lock().unwrap().len(), 1);

    // Repeat once BOTH count delta >= 10 AND elapsed >= 1800s: fires problem.milestone
    let (p12, new12) = store.record(&ev, Some(2900.0));
    hooks::dispatch(&p12, new12, store, Some(2900.0), &d);
    assert_eq!(posts.lock().unwrap().len(), 2);
    let second = j(std::str::from_utf8(&posts.lock().unwrap()[1].2).unwrap());
    assert_eq!(second["event"], "problem.milestone");
    assert_eq!(second["problem"]["count"], 12);
}

#[test]
fn a_webhook_without_a_secret_sends_no_signature() {
    let h = Hk { f: Fx::new() };
    h.write_hooks(json!({"webhooks": [{"name": "plain", "url": "http://127.0.0.1:9/h"}], "commands": []}));
    let (posts, spawned): (Posts, Spawned) = Default::default();
    let ev = events::event_from_journal(&coredump(), &sys_env(&no_runner, true)).unwrap();
    let (p, new) = h.f.store.record(&ev, None);
    let res = hooks::dispatch(&p, new, &h.f.store, None, &delivery(&posts, &spawned, Ok(204)));
    assert_eq!((res[0]["ok"].clone(), res[0]["status"].clone()), (json!(true), json!(204)));
    assert!(header(&posts.lock().unwrap()[0].1, "x-obuntu-doctor-signature").is_none());
}

#[test]
fn paused_quiet_disabled_cleartext_and_network_error_safety() {
    let h = Hk { f: Fx::new() };
    h.write_hooks(json!({
        "webhooks": [
            {"name": "disabled-one", "url": "https://example.invalid/a", "enabled": false},
            {"name": "cleartext", "url": "http://remote.invalid/insecure", "enabled": true},
            {"name": "failing", "url": "https://example.invalid/b", "enabled": true},
        ],
        "commands": [["/usr/bin/true", "--notify"]],
    }));
    let store = &h.f.store;
    let dispatched = RefCell::new(0);
    let count = |_: &Value, _: bool| *dispatched.borrow_mut() += 1;
    // Paused doctor never ingests or dispatches
    h.f.set_enabled(false);
    let ev = events::event_from_journal(&cd().name("obuntu-bar").build(), &sys_env(&no_runner, true));
    assert!(events::ingest(ev, store, None, &count).is_none());
    assert_eq!(*dispatched.borrow(), 0);
    h.f.set_enabled(true);

    // Panel task and error notification events skip the duplicate desktop toast (quiet)
    // while still firing push hooks so external watchers see them immediately.
    let qev = events::event_from_task("Backup", "disk full", Some(1), &no_runner);
    assert!(events::ingest(Some(qev), store, Some(&h.f.notifier()), &count).is_some());
    assert!(h.f.popups.borrow().is_empty());
    assert_eq!(*dispatched.borrow(), 1);
    let nev = events::event_from_notification("Sync error", "offline", "obuntu-sync", &no_runner);
    assert!(events::ingest(Some(nev), store, Some(&h.f.notifier()), &count).is_some());
    assert!(h.f.popups.borrow().is_empty());
    assert_eq!(*dispatched.borrow(), 2);
    // Test-harness coredumps set both quiet and no_hooks, suppressing both toast and hooks.
    let th = events::event_from_journal(
        &cd().name("foo-runner").exe("/opt/foo/bin/foo-runner").cmd("/opt/foo/bin/foo-runner --test-threads=1").build(),
        &sys_env(&no_runner, true),
    );
    assert!(events::ingest(th, store, Some(&h.f.notifier()), &count).is_some());
    assert!(h.f.popups.borrow().is_empty());
    assert_eq!(*dispatched.borrow(), 2);
    // Loud coredump fires both toast and hooks.
    let ev = events::event_from_journal(&cd().name("obuntu-bar").exe("/usr/local/bin/obuntu-bar").build(), &sys_env(&no_runner, true));
    assert!(events::ingest(ev, store, Some(&h.f.notifier()), &count).is_some());
    assert_eq!(h.f.popups.borrow().len(), 1);
    assert_eq!(*dispatched.borrow(), 3);

    // CLI `record --source task` delivers webhook synchronously before exiting even when delivery.async_mode is true.
    let (rec_posts, rec_spawned): (Posts, Spawned) = Default::default();
    let rec_delivery = Delivery { poster: fake_poster(&rec_posts, Ok(202)), spawn: fake_spawn(&rec_spawned), async_mode: true };
    let exec = |_: &[String]| (0, String::new());
    let (rc, _, _) = h.f.cli_with(
        &["record", "--source", "task", "--title", "Panel task", "--log", "boom", "--code", "1"],
        &no_runner,
        &exec,
        &FakeAi::default(),
        rec_delivery,
        "",
    );
    assert_eq!(rc, 0);
    assert_eq!(rec_posts.lock().unwrap().len(), 1);

    // Network errors and cleartext URLs never raise; local commands still get env vars
    let ev = events::event_from_journal(&cd().name("obuntu-bar").exe("/usr/local/bin/obuntu-bar").sig("SIGABRT").build(), &sys_env(&no_runner, true)).unwrap();
    let (p, is_new) = store.record(&ev, None);
    let (posts, spawned): (Posts, Spawned) = Default::default();
    let res = hooks::dispatch(&p, is_new, store, None, &delivery(&posts, &spawned, Err("network down".into())));
    let by_name: HashMap<String, &Value> = res.iter().map(|r| (r.get("name").or(r.get("command")).and_then(|n| n.as_str()).unwrap().to_string(), r)).collect();
    assert!(!by_name.contains_key("disabled-one"));
    assert_eq!(by_name["cleartext"]["ok"], false);
    assert_eq!(by_name["failing"]["ok"], false);
    assert_eq!(spawned.lock().unwrap().len(), 1);
    let (argv, env) = spawned.lock().unwrap()[0].clone();
    assert_eq!(argv, ["/usr/bin/true", "--notify"]);
    assert_eq!(env["OBUNTU_DOCTOR_PROBLEM_ID"], gs(&p, "id"));
    assert_eq!(env["OBUNTU_DOCTOR_EVENT"], "problem.new");
    assert_eq!((env["OBUNTU_DOCTOR_KIND"].as_str(), env["OBUNTU_DOCTOR_COUNT"].as_str(), env["OBUNTU_DOCTOR_ORIGIN"].as_str()), ("crash", "1", "obuntu"));
}

#[test]
fn async_delivery_never_blocks_the_caller() {
    let h = Hk { f: Fx::new() };
    h.write_hooks(json!({"webhooks": [{"name": "slow", "url": "https://example.invalid/slow"}], "commands": []}));
    let (done_tx, done_rx) = std::sync::mpsc::channel::<String>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let done_tx = Mutex::new(done_tx);
    let release_rx = Mutex::new(release_rx);
    let poster: Poster = Arc::new(move |url: &str, _h: &[(String, String)], _b: &[u8]| {
        let _ = release_rx.lock().unwrap().recv_timeout(Duration::from_secs(5));
        let _ = done_tx.lock().unwrap().send(url.to_string());
        Ok(200)
    });
    let d = Delivery { poster, spawn: hooks::default_spawn(), async_mode: true };
    let ev = events::event_from_journal(&coredump(), &sys_env(&no_runner, true)).unwrap();
    let (p, new) = h.f.store.record(&ev, None);
    // If dispatch blocked on the poster, this call would wait for release_tx (which hasn't fired yet).
    let res = hooks::dispatch(&p, new, &h.f.store, None, &d);
    assert_eq!((gs(&res[0], "name"), res[0]["queued"].clone()), ("slow", json!(true)));
    assert!(done_rx.try_recv().is_err());
    release_tx.send(()).unwrap();
    assert_eq!(done_rx.recv_timeout(Duration::from_secs(5)).unwrap(), "https://example.invalid/slow");
}

#[test]
fn cli_hook_add_list_redacts_test_and_remove() {
    let f = Fx::new();
    let (posts, spawned): (Posts, Spawned) = Default::default();
    let exec = |_: &[String]| (0, String::new());
    let go = |args: &[&str]| f.cli_with(args, &no_runner, &exec, &FakeAi::default(), delivery(&posts, &spawned, Ok(200)), "");
    let (code, out, err) = go(&["hook", "add", "--name", "t3", "--url", "https://hooks.example.invalid/v1/super-secret-token-xyz", "--secret", "s3cr3t", "--json"]);
    assert_eq!(code, 0, "{err}");
    assert!(!out.contains("super-secret-token-xyz"));
    assert!(!out.contains("s3cr3t"));

    let (code, out, _) = go(&["hook", "list", "--json"]);
    assert_eq!(code, 0);
    let listed = j(&out)["webhooks"].clone();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["url"], "https://hooks.example.invalid/v1/***");
    assert_eq!(listed[0]["secret"], "configured");
    assert!(!out.contains("super-secret-token-xyz"));
    // the config file itself is private
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&f.store.paths.hooks).unwrap().permissions().mode() & 0o777, 0o600);
    }

    let (code, _, err) = go(&["hook", "test", "--json"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(posts.lock().unwrap().len(), 1);
    let pay = j(std::str::from_utf8(&posts.lock().unwrap()[0].2).unwrap());
    assert_eq!(pay["event"], "problem.test");
    assert_eq!(pay["problem"]["id"], "hook-test");

    assert_eq!(go(&["hook", "remove", "t3"]).0, 0);
    assert_eq!(j(&go(&["hook", "list", "--json"]).1)["webhooks"], json!([]));
    assert_eq!(go(&["hook", "remove", "t3"]).0, 1);
    assert_eq!(go(&["hook", "test"]).0, 1); // nothing left to test
}

#[test]
fn cli_hook_add_refuses_cleartext_and_missing_fields() {
    let f = Fx::new();
    assert_eq!(f.run_cli(&["hook", "add", "--name", "x", "--url", "http://remote.invalid/x"]).0, 2);
    assert_eq!(f.run_cli(&["hook", "add", "--name", "x"]).0, 2);
    assert_eq!(f.run_cli(&["hook", "add", "--name", "lo", "--url", "http://localhost:8080/x", "--disabled", "--min-delta", "3"]).0, 0);
    let listed = j(&f.run_cli(&["hook", "list", "--json"]).1)["webhooks"][0].clone();
    assert_eq!((listed["enabled"].clone(), listed["min_repeat_delta"].clone(), listed["min_repeat_seconds"].clone()), (json!(false), json!(3), json!(1800)));
    assert_eq!(f.run_cli(&["hook", "bogus"]).0, 2);
    assert!(f.run_cli(&["hook"]).1.contains("lo "));
}

#[test]
fn url_rules_and_redaction() {
    for ok in ["https://example.com/x", "http://127.0.0.1:8080/x", "http://localhost/x", "http://[::1]:9/x"] {
        assert!(hooks::url_allowed(ok), "{ok}");
    }
    for bad in ["http://example.com/x", "ftp://example.com", "https://", "example.com", "", "https://a.b/x\nurl=file:///etc/passwd"] {
        assert!(!hooks::url_allowed(bad), "{bad}");
    }
    assert_eq!(hooks::redact_url("https://h.example/a/b/c?token=1"), "https://h.example/a/***");
    assert_eq!(hooks::redact_url("https://h.example/onlyone"), "https://h.example/***");
    assert_eq!(hooks::redact_url("https://h.example"), "https://h.example");
    assert_eq!(hooks::redact_url("https://user:pw@h.example/a/b"), "https://h.example/a/***");
    assert_eq!(hooks::redact_url("nonsense"), "<invalid>");
}

#[test]
fn curl_gets_everything_sensitive_on_stdin_never_on_the_command_line() {
    let cfg = hooks::curl_config(
        "https://h.example/v1/tok\"en",
        &[("X-Obuntu-Doctor-Signature".to_string(), "sha256=abc".to_string())],
        br#"{"event_id":"a:1:2","event":"problem.new","problem":{"id":"a","kind":"crash","count":1,"origin":"obuntu"}}"#,
    );
    assert!(cfg.contains("url = \"https://h.example/v1/tok\\\"en\"\n"));
    assert!(cfg.contains("header = \"X-Obuntu-Doctor-Signature: sha256=abc\"\n"));
    assert!(cfg.contains("data-binary = \"{\\\"event_id\\\":\\\"a:1:2\\\""));
    assert!(cfg.contains("max-time = 5\n") && cfg.contains("request = \"POST\"\n"));
    // hmac vector (RFC 4231 test case 2)
    assert_eq!(hooks::sign_body("Jefe", b"what do ya want for nothing?"), "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
}

#[test]
fn json_printing_matches_pythons_json_dumps() {
    let v = json!({"a": [1, 2, {"b": null}], "é": "ü€𝄞", "e": [], "o": {}, "t": true, "f": 1.5});
    assert_eq!(dumps(&v), r#"{"a": [1, 2, {"b": null}], "\u00e9": "\u00fc\u20ac\ud834\udd1e", "e": [], "o": {}, "t": true, "f": 1.5}"#);
    assert_eq!(util::dumps_compact(&v), r#"{"a":[1,2,{"b":null}],"\u00e9":"\u00fc\u20ac\ud834\udd1e","e":[],"o":{},"t":true,"f":1.5}"#);
    assert_eq!(util::dumps_indent(&json!({"a": [1, {"b": 2}], "e": []}), 1), "{\n \"a\": [\n  1,\n  {\n   \"b\": 2\n  }\n ],\n \"e\": []\n}");
    assert_eq!(dumps(&json!("a\"b\\c\n\u{7f}")), "\"a\\\"b\\\\c\\n\\u007f\"");
}

#[test]
fn local_time_helpers_round_trip() {
    let t = util::mktime(2026, 12, 17, 10, 30, 5);
    assert_eq!(util::strftime("%Y-%m-%d %H:%M:%S", t), "2026-12-17 10:30:05");
    assert_eq!(util::strptime_local("2026-12-17 10:30:05", "%Y-%m-%d %H:%M:%S"), Some(t));
    assert_eq!(util::strptime_local("2026-12-17 10:30:05 junk", "%Y-%m-%d %H:%M:%S"), None);
}

#[test]
fn coredump_fingerprinting_distinguishes_hosted_apps_and_crashing_symbols() {
    let h = Hk { f: Fx::new() };
    h.write_hooks(json!({"webhooks": [{"name": "watcher", "url": "https://example.invalid/hook", "enabled": true}], "commands": []}));
    let (posts, spawned): (Posts, Spawned) = Default::default();
    let d = delivery(&posts, &spawned, Ok(202));
    let dispatch = |p: &Value, is_new: bool| {
        hooks::dispatch(p, is_new, &h.f.store, None, &d);
    };
    let n = h.f.notifier();
    let env = sys_env(&no_runner, true);

    // 1. Same runtime (obuntu-mac) + same signal (SIGABRT) on two different .app bundles -> two distinct problems, both push problem.new
    let blender = cd()
        .name("obuntu-mac")
        .sig("SIGABRT")
        .exe("/opt/obuntu-mac/obuntu-mac")
        .cmd("obuntu-mac run /Applications/Blender.app/Contents/MacOS/Blender")
        .build();
    let teams_wv = cd()
        .name("obuntu-mac")
        .sig("SIGABRT")
        .exe("/opt/obuntu-mac/obuntu-mac")
        .cmd("obuntu-mac run '/apps/Microsoft Teams.app/Contents/Helpers/Microsoft Teams WebView.app/Contents/MacOS/Microsoft Teams WebView' --embedded-browser-webview")
        .build();
    daemon::handle_entries([blender, teams_wv].into_iter(), &h.f.store, &n, &env, &dispatch);
    assert_eq!(h.f.store.all().len(), 2);
    assert_eq!(posts.lock().unwrap().len(), 2);
    let targets: std::collections::BTreeSet<String> = h.f.store.all().iter().map(|p| gs(&p["evidence"], "target").to_string()).collect();
    assert_eq!(targets, ["Blender.app", "Microsoft Teams WebView.app"].iter().map(|s| s.to_string()).collect());

    // 2. Same app + same signal (SIGSEGV) with different crashing stack symbols (skipping libc/n/a) -> two distinct problems, both push problem.new
    let mut msg_a = cd()
        .name("CrBrowserMain")
        .sig("SIGSEGV")
        .exe("/opt/obuntu-mac/obuntu-mac")
        .cmd("/opt/obuntu-mac/obuntu-mac open /Applications/Spotify.app")
        .build();
    msg_a.insert(
        "MESSAGE".into(),
        "Process 100 (CrBrowserMain) dumped core.\n\nStack trace of thread 100:\n\
         #0  0x00007f0000000001 n/a (n/a + 0x0)\n\
         #1  0x00007f0000000002 __pthread_kill_implementation (libc.so.6 + 0x98ebb)\n\
         #2  0x00007f0000000003 objc_msgForward (libobjc.so.4 + 0x42)\n\n\
         Stack trace of thread 101:\n\
         #0  0x00007f0000000009 other_thread_fn (obuntu-mac + 0x10)\n"
            .into(),
    );
    let mut msg_b = cd()
        .name("CrBrowserMain")
        .sig("SIGSEGV")
        .exe("/opt/obuntu-mac/obuntu-mac")
        .cmd("/opt/obuntu-mac/obuntu-mac open /Applications/Spotify.app")
        .build();
    msg_b.insert(
        "MESSAGE".into(),
        "Process 101 (CrBrowserMain) dumped core.\n\nStack trace of thread 101:\n\
         #0  0x000055555558a123 obuntu_swift_invoke (obuntu-mac + 0x3a123)\n\
         #1  0x00007f0000005000 swift::heap::release_n (libswiftCore.so + 0x5678)\n"
            .into(),
    );
    // Repeat of msg_b at a different address/PID must still group into the same problem
    let mut msg_b_repeat = msg_b.clone();
    msg_b_repeat.insert(
        "MESSAGE".into(),
        "Process 202 (CrBrowserMain) dumped core.\n\nStack trace of thread 202:\n\
         #0  0x000066666669b456 obuntu_swift_invoke (obuntu-mac + 0x3a123)\n"
            .into(),
    );
    daemon::handle_entries([msg_a, msg_b, msg_b_repeat].into_iter(), &h.f.store, &n, &env, &dispatch);
    assert_eq!(h.f.store.all().len(), 4);
    assert_eq!(posts.lock().unwrap().len(), 4);
    let syms: HashMap<String, i64> = h
        .f
        .store
        .all()
        .iter()
        .filter(|p| !gs(&p["evidence"], "symbol").is_empty())
        .map(|p| (gs(&p["evidence"], "symbol").to_string(), p["count"].as_i64().unwrap()))
        .collect();
    assert_eq!(syms.get("objc_msgForward"), Some(&1));
    assert_eq!(syms.get("obuntu_swift_invoke"), Some(&2));

    // 3. Multi-app script runtime (python3) distinguishes different scripts and -m modules
    assert_eq!(events::cmdline_target("python3", "/usr/bin/python3 -u /opt/tools/worker.py --port 8080").as_deref(), Some("worker.py"));
    assert_eq!(events::cmdline_target("python3", "/usr/bin/python3 -m http.server 8000").as_deref(), Some("http.server"));
    // Non-runtime app keeps legacy sig-only extra_fp when no .app or stack trace is present
    let (legacy_fp, legacy_target, legacy_sym) = events::coredump_extra_fp("SIGSEGV", "obuntu-widget", "/usr/bin/python3 /usr/local/bin/obuntu-widget serve", "Process 42 (obuntu-widget) dumped core.");
    assert_eq!((legacy_fp.as_str(), legacy_target, legacy_sym), ("SIGSEGV", None, None));
}

#[test]
fn test_harness_coredumps_stay_quiet_without_popups_or_webhooks() {
    let h = Hk { f: Fx::new() };
    h.write_hooks(json!({"webhooks": [{"name": "watcher", "url": "https://example.invalid/hook", "enabled": true}], "commands": []}));
    let (posts, spawned): (Posts, Spawned) = Default::default();
    let d = delivery(&posts, &spawned, Ok(202));
    let dispatch = |p: &Value, is_new: bool| {
        hooks::dispatch(p, is_new, &h.f.store, None, &d);
    };
    let n = h.f.notifier();
    let env = sys_env(&no_runner, true);

    let timeout_crash = cd()
        .name("timeout")
        .sig("SIGSEGV")
        .exe("/usr/lib/cargo/bin/coreutils/timeout")
        .cmd("timeout 60 /opt/proj/target/debug/deps/foo-deadbeef --test-threads=1")
        .build();
    let cargo_dep_crash = cd()
        .name("obuntu_mac-8841")
        .sig("SIGSEGV")
        .exe("/opt/proj/target-main/debug/deps/obuntu_mac-8841abcdef012345")
        .cmd("/opt/proj/target-main/debug/deps/obuntu_mac-8841abcdef012345 --nocapture")
        .build();
    let test_threads_crash = cd()
        .name("custom-runner")
        .sig("SIGABRT")
        .exe("/opt/proj/bin/custom-runner")
        .cmd("/opt/proj/bin/custom-runner --test-threads=1 suite::case")
        .build();

    daemon::handle_entries([timeout_crash, cargo_dep_crash, test_threads_crash].into_iter(), &h.f.store, &n, &env, &dispatch);
    // Recorded quietly for inspection, but ZERO popups and ZERO webhook pushes; the `timeout` wrapper's copy of its
    // child's crash is not recorded at all (the child has its own entry)
    assert_eq!(h.f.store.all().len(), 2);
    assert!(h.f.popups.borrow().is_empty());
    assert!(posts.lock().unwrap().is_empty());
    for p in h.f.store.all() {
        assert_eq!(gs(&p["evidence"], "test harness"), "yes");
    }

    // A real application crash still pops up and fires the webhook immediately
    let real_crash = cd().name("real-app").sig("SIGSEGV").exe("/usr/bin/real-app").cmd("/usr/bin/real-app").build();
    daemon::handle_entries([real_crash].into_iter(), &h.f.store, &n, &env, &dispatch);
    assert_eq!(h.f.popups.borrow().len(), 1);
    assert_eq!(posts.lock().unwrap().len(), 1);
}

#[test]
fn journal_byte_array_message_decodes_stack_trace() {
    let f = Fx::new();
    let n = f.notifier();
    let msg = b"Process 55 (obuntu-mac) dumped core.\n\nStack trace of thread 55:\n#0  0x0000555555551234 my_crash_fn (obuntu-mac + 0x1234)\n";
    let bytes_val: Vec<u8> = msg.to_vec();
    let row = json!({
        "MESSAGE_ID": events::MSG_COREDUMP,
        "COREDUMP_SIGNAL_NAME": "SIGSEGV",
        "COREDUMP_EXE": "/opt/obuntu-mac/obuntu-mac",
        "COREDUMP_COMM": "obuntu-mac",
        "COREDUMP_PID": "55",
        "COREDUMP_UID": uid().to_string(),
        "COREDUMP_CMDLINE": "/opt/obuntu-mac/obuntu-mac open /Applications/Demo.app",
        "MESSAGE": bytes_val,
    })
    .to_string();
    let got = daemon::handle_lines([row].into_iter(), &f.store, &n, &sys_env(&no_runner, true), &|_, _| {});
    assert_eq!(got, 1);
    let p = f.first();
    assert_eq!(gs(&p["evidence"], "target"), "Demo.app");
    assert_eq!(gs(&p["evidence"], "symbol"), "my_crash_fn");
}

#[test]
fn transient_t3code_scopes_and_timeout_variants_stay_quiet_without_hooks() {
    let h = Hk { f: Fx::new() };
    h.write_hooks(json!({"webhooks": [{"name": "watcher", "url": "https://example.invalid/hook", "enabled": true}], "commands": []}));
    let (posts, spawned): (Posts, Spawned) = Default::default();
    let d = delivery(&posts, &spawned, Ok(202));
    let dispatch = |p: &Value, is_new: bool| {
        hooks::dispatch(p, is_new, &h.f.store, None, &d);
    };
    let n = h.f.notifier();
    let run = fake_runner(&[("dpkg -S", "coreutils-from-uutils: /usr/bin/timeout\n")]);
    let env = sys_env(&run, true);

    // 1. Transient t3code-*.scope unit failures (both user and system, and no-coredump crash fallback) are quiet + no_hooks
    let scope_exit = unitfail("t3code-agent-1234.scope", true, "exit-code");
    let scope_timeout = unitfail("t3code-cmd-9876.scope", false, "timeout");
    let ev_exit = events::event_from_journal(&scope_exit, &env).unwrap();
    let ev_timeout = events::event_from_journal(&scope_timeout, &env).unwrap();
    assert_eq!((ev_exit["quiet"].clone(), ev_exit["no_hooks"].clone()), (json!(true), json!(true)));
    assert_eq!((ev_timeout["quiet"].clone(), ev_timeout["no_hooks"].clone()), (json!(true), json!(true)));
    assert_eq!(gs(&ev_exit["evidence"], "transient scope"), "yes");
    let ev_no_cd = events::event_from_journal(&unitfail("t3code-run-55.scope", true, "signal"), &sys_env(&no_runner, false)).unwrap();
    assert_eq!((ev_no_cd["quiet"].clone(), ev_no_cd["no_hooks"].clone()), (json!(true), json!(true)));
    assert_eq!(gs(&ev_no_cd["evidence"], "transient scope"), "yes");

    // 2. timeout signal-passthrough coredumps across GNU / rust-coreutils / multicall variants and target-triple cargo tests
    let timeout_usr = cd()
        .name("timeout")
        .sig("SIGSEGV")
        .exe("/usr/bin/timeout")
        .cmd("timeout 30 /usr/local/bin/obuntu-phone serve")
        .build();
    let timeout_uutils = cd()
        .name("coreutils")
        .sig("SIGABRT")
        .exe("/usr/lib/cargo/bin/coreutils/timeout")
        .cmd("timeout 15 /opt/demo/bin")
        .build();
    let timeout_multicall = cd()
        .name("coreutils")
        .sig("SIGSEGV")
        .exe("/usr/bin/coreutils")
        .cmd("/usr/bin/coreutils --coreutils-prog=timeout 20 /opt/demo/bin")
        .build();
    let cargo_triple = cd()
        .name("obuntu_doctor-99")
        .sig("SIGABRT")
        .exe("/opt/proj/target/x86_64-unknown-linux-gnu/debug/deps/obuntu_doctor-99abcdef")
        .cmd("/opt/proj/target/x86_64-unknown-linux-gnu/debug/deps/obuntu_doctor-99abcdef")
        .build();

    // a timeout wrapper's own coredump is never a problem of its own (the wrapped program has its own entry)
    for t in [&timeout_usr, &timeout_uutils, &timeout_multicall] {
        assert!(events::event_from_journal(t, &env).is_none());
    }

    daemon::handle_entries(
        [scope_exit, scope_timeout, timeout_usr, timeout_uutils, timeout_multicall, cargo_triple].into_iter(),
        &h.f.store,
        &n,
        &env,
        &dispatch,
    );
    // Recorded quietly (timeout wrappers not at all), ZERO desktop toasts and ZERO webhook pushes
    assert_eq!(h.f.store.all().len(), 3);
    assert!(h.f.popups.borrow().is_empty());
    assert!(posts.lock().unwrap().is_empty());

    // 3. Real crashes and service failures still push immediately (even when launched inside a t3code-*.scope)
    let mut mac_in_scope = cd()
        .name("obuntu-mac")
        .sig("SIGSEGV")
        .exe("/opt/obuntu-mac/obuntu-mac")
        .cmd("obuntu-mac run /Applications/Demo.app/Contents/MacOS/Demo")
        .build();
    mac_in_scope.insert("COREDUMP_USER_UNIT".into(), "t3code-agent-42.scope".into());
    let sys_svc = unitfail("finalrd.service", false, "exit-code");
    let user_app = cd().name("firefox").sig("SIGSEGV").exe("/usr/bin/firefox").cmd("/usr/bin/firefox").build();

    daemon::handle_entries([mac_in_scope, sys_svc, user_app].into_iter(), &h.f.store, &n, &env, &dispatch);
    assert_eq!(posts.lock().unwrap().len(), 3);
    // Pop-ups are capped at NOTIFY_MAX (2) + 1 summary, proving loud notifications fired immediately
    assert!(!h.f.popups.borrow().is_empty());
    assert!(h.f.popup_titles().iter().any(|t| t.contains("obuntu-mac")));
    assert!(h.f.popup_titles().iter().any(|t| t.contains("finalrd")));
}

#[test]
fn async_hook_burst_stays_bounded_and_never_blocks_or_panics() {
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Condvar;
    use std::thread::ThreadId;
    use std::time::Instant;

    let h = Hk { f: Fx::new() };
    h.write_hooks(json!({
        "webhooks": [{"name": "burst", "url": "https://example.invalid/burst"}],
        "commands": [["/usr/bin/true", "--burst"]],
    }));

    // 1. Burst of 60 events against an isolated bounded pool with a gated slow poster:
    //    verifies caller never blocks, thread count is strictly <= MAX_HOOK_WORKERS, and excess drops cleanly.
    let pool = hooks::HookPool::new(hooks::MAX_HOOK_WORKERS, 16);
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let active = Arc::new(AtomicUsize::new(0));
    let max_concurrent = Arc::new(AtomicUsize::new(0));
    let delivered = Arc::new(AtomicUsize::new(0));
    let threads: Arc<Mutex<HashSet<ThreadId>>> = Arc::new(Mutex::new(HashSet::new()));
    let spawned: Spawned = Default::default();

    let gate_p = Arc::clone(&gate);
    let active_p = Arc::clone(&active);
    let max_p = Arc::clone(&max_concurrent);
    let delivered_p = Arc::clone(&delivered);
    let threads_p = Arc::clone(&threads);
    let poster: Poster = Arc::new(move |_url: &str, _h: &[(String, String)], _b: &[u8]| {
        threads_p.lock().unwrap().insert(std::thread::current().id());
        let cur = active_p.fetch_add(1, Ordering::SeqCst) + 1;
        max_p.fetch_max(cur, Ordering::SeqCst);
        let (lock, cv) = &*gate_p;
        let mut open = lock.lock().unwrap();
        let wait_deadline = Instant::now() + Duration::from_secs(30);
        while !*open {
            let rem = wait_deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                break;
            }
            let (g, _) = cv.wait_timeout(open, rem).unwrap();
            open = g;
        }
        drop(open);
        delivered_p.fetch_add(1, Ordering::SeqCst);
        active_p.fetch_sub(1, Ordering::SeqCst);
        Ok(200)
    });
    let d = Delivery { poster, spawn: fake_spawn(&spawned), async_mode: true };

    let start = Instant::now();
    let mut queued_events = 0usize;
    let mut dropped_events = 0usize;
    for i in 0..60 {
        let prob = json!({"id": format!("burst-{i:03}"), "kind": "crash", "count": 1, "origin": {"origin": "obuntu"}});
        let res = hooks::dispatch_with_pool(&prob, true, &h.f.store, Some(1000.0 + i as f64), &d, &pool);
        assert_eq!(res.len(), 2);
        if res[0]["queued"] == json!(true) {
            queued_events += 1;
        } else {
            assert_eq!(res[0]["dropped"], json!(true));
            dropped_events += 1;
        }
    }
    // Caller returned while the gated posters are still blocked (deterministic non-blocking proof,
    // independent of overlayfs fsync latency across 120 metadata writes on busy CI runners).
    assert_eq!(delivered.load(Ordering::SeqCst), 0, "dispatch burst waited for gated poster to complete");
    let _ = start;
    assert!(queued_events >= 1 && queued_events <= 16 + hooks::MAX_HOOK_WORKERS);
    assert!(dropped_events > 0 && pool.dropped() == dropped_events);

    // Release the gate and wait for all queued deliveries to complete.
    {
        let (lock, cv) = &*gate;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
    let wait_start = Instant::now();
    while wait_start.elapsed() < Duration::from_secs(10) {
        let done_webhooks = delivered.load(Ordering::SeqCst);
        let done_cmds = spawned.lock().unwrap().len();
        if done_webhooks >= queued_events && done_cmds >= queued_events {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let got_delivered = delivered.load(Ordering::SeqCst);
    let got_spawned = spawned.lock().unwrap().len();
    let thread_count = threads.lock().unwrap().len();
    assert_eq!(got_delivered, queued_events);
    assert_eq!(got_spawned, queued_events);
    assert!(max_concurrent.load(Ordering::SeqCst) <= hooks::MAX_HOOK_WORKERS);
    assert!(thread_count <= hooks::MAX_HOOK_WORKERS);
    assert!(pool.peak_workers() <= hooks::MAX_HOOK_WORKERS);

    // 2. End-to-end burst of 55 fast events through the global hooks::dispatch pool.
    let h2 = Hk { f: Fx::new() };
    h2.write_hooks(json!({"webhooks": [{"name": "fast", "url": "https://example.invalid/fast"}], "commands": []}));
    let fast_active = Arc::new(AtomicUsize::new(0));
    let fast_max = Arc::new(AtomicUsize::new(0));
    let fast_done = Arc::new(AtomicUsize::new(0));
    let fast_threads: Arc<Mutex<HashSet<ThreadId>>> = Arc::new(Mutex::new(HashSet::new()));
    let fa = Arc::clone(&fast_active);
    let fm = Arc::clone(&fast_max);
    let fd = Arc::clone(&fast_done);
    let ft = Arc::clone(&fast_threads);
    let fast_poster: Poster = Arc::new(move |_url: &str, _h: &[(String, String)], _b: &[u8]| {
        ft.lock().unwrap().insert(std::thread::current().id());
        let cur = fa.fetch_add(1, Ordering::SeqCst) + 1;
        fm.fetch_max(cur, Ordering::SeqCst);
        fd.fetch_add(1, Ordering::SeqCst);
        fa.fetch_sub(1, Ordering::SeqCst);
        Ok(200)
    });
    let fast_d = Delivery { poster: fast_poster, spawn: hooks::default_spawn(), async_mode: true };
    let mut fast_queued = 0usize;
    for i in 0..55 {
        let prob = json!({"id": format!("fast-{i:03}"), "kind": "crash", "count": 1, "origin": {"origin": "obuntu"}});
        let res = hooks::dispatch(&prob, true, &h2.f.store, Some(2000.0 + i as f64), &fast_d);
        if res.first().and_then(|v| v["queued"].as_bool()).unwrap_or(false) {
            fast_queued += 1;
        }
    }
    let wait_fast = Instant::now();
    while fast_done.load(Ordering::SeqCst) < fast_queued && wait_fast.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(5));
    }
    let fast_thread_count = fast_threads.lock().unwrap().len();
    assert!(fast_queued > 0);
    assert_eq!(fast_done.load(Ordering::SeqCst), fast_queued);
    assert!(fast_max.load(Ordering::SeqCst) <= hooks::MAX_HOOK_WORKERS);
    assert!(fast_thread_count <= hooks::MAX_HOOK_WORKERS);
}

#[test]
fn run_full_pipe_readers_join_cleanly_on_timeout() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ActiveGuard(Arc<AtomicUsize>);
    impl Drop for ActiveGuard {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    let spawned = Arc::new(AtomicUsize::new(0));
    let active = Arc::new(AtomicUsize::new(0));
    let spawned_c = Arc::clone(&spawned);
    let active_c = Arc::clone(&active);
    let counting_spawner = move |name: &str, stack_size: usize, f: Box<dyn FnOnce() + Send + 'static>| {
        spawned_c.fetch_add(1, Ordering::SeqCst);
        active_c.fetch_add(1, Ordering::SeqCst);
        let active_bg = Arc::clone(&active_c);
        std::thread::Builder::new().name(name.into()).stack_size(stack_size).spawn(move || {
            let _guard = ActiveGuard(active_bg);
            f();
        })
    };

    let res = util::run_full_with_spawner(
        &["sh", "-c", "echo hi; exec sleep 10"],
        Duration::from_millis(80),
        Some("stdin-data\n"),
        None,
        &[],
        &counting_spawner,
    );
    assert!(matches!(res, Err(util::RunErr::Timeout)));
    assert!(spawned.load(Ordering::SeqCst) >= 2);
    // Every spawned reader/writer thread must already be joined before run_full returns.
    assert_eq!(active.load(Ordering::SeqCst), 0);
}

#[test]
fn run_full_never_panics_on_thread_spawn_failure() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let always_would_block = |_name: &str, _stack: usize, _f: Box<dyn FnOnce() + Send + 'static>| -> std::io::Result<std::thread::JoinHandle<()>> {
        Err(std::io::Error::from(std::io::ErrorKind::WouldBlock))
    };

    // 1. Stdin + stdout + stderr all work inline with zero helper threads.
    let ran = util::run_full_with_spawner(
        &["sh", "-c", "cat; echo err-line >&2"],
        Duration::from_secs(5),
        Some("hello-inline\n"),
        None,
        &[],
        &always_would_block,
    )
    .expect("inline fallback should succeed");
    assert_eq!(ran.code, 0);
    assert_eq!(ran.stdout, "hello-inline\n");
    assert_eq!(ran.stderr, "err-line\n");

    // 2. Large (>64KB pipe buffer) simultaneous stdout + stderr does not deadlock when thread spawn fails.
    let big = util::run_full_with_spawner(
        &["python3", "-c", "import sys; sys.stdout.write('A'*131072); sys.stderr.write('B'*131072)"],
        Duration::from_secs(5),
        None,
        None,
        &[],
        &always_would_block,
    )
    .expect("large inline pipe output should succeed without deadlock");
    assert_eq!(big.code, 0);
    assert_eq!(big.stdout.len(), 131072);
    assert_eq!(big.stderr.len(), 131072);

    // 3. Timeout still fires cleanly when thread spawn fails.
    let timed = util::run_full_with_spawner(&["sleep", "10"], Duration::from_millis(80), None, None, &[], &always_would_block);
    assert!(matches!(timed, Err(util::RunErr::Timeout)));

    // 4. Partial spawn failure: 1st thread spawns, subsequent spawns fail with WouldBlock; spawned thread is still joined.
    struct ActiveGuard(Arc<AtomicUsize>);
    impl Drop for ActiveGuard {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }
    let attempts = Arc::new(AtomicUsize::new(0));
    let active = Arc::new(AtomicUsize::new(0));
    let attempts_c = Arc::clone(&attempts);
    let active_c = Arc::clone(&active);
    let partial_spawner = move |name: &str, stack: usize, f: Box<dyn FnOnce() + Send + 'static>| {
        if attempts_c.fetch_add(1, Ordering::SeqCst) == 0 {
            active_c.fetch_add(1, Ordering::SeqCst);
            let active_bg = Arc::clone(&active_c);
            std::thread::Builder::new().name(name.into()).stack_size(stack).spawn(move || {
                let _guard = ActiveGuard(active_bg);
                f();
            })
        } else {
            Err(std::io::Error::from(std::io::ErrorKind::WouldBlock))
        }
    };
    let mixed = util::run_full_with_spawner(
        &["sh", "-c", "cat; echo mixed-err >&2"],
        Duration::from_secs(5),
        Some("mixed-in\n"),
        None,
        &[],
        &partial_spawner,
    )
    .expect("partial spawn failure should succeed");
    assert_eq!(mixed.code, 0);
    assert_eq!(mixed.stdout, "mixed-in\n");
    assert_eq!(mixed.stderr, "mixed-err\n");
    assert_eq!(active.load(Ordering::SeqCst), 0);
}

#[test]
fn a_desktop_service_that_lost_the_display_at_sign_out_is_not_a_problem() {
    let gone = "Dec 21 12:47:36 pc xdg-desktop-portal-gtk[6869]: Error reading events from display: Broken pipe\n\
                Dec 21 12:47:36 pc systemd[6216]: xdg-desktop-portal-gtk.service: Main process exited, code=exited, status=1/FAILURE\n\
                Dec 21 12:47:36 pc systemd[6216]: xdg-desktop-portal-gtk.service: Failed with result 'exit-code'.\n";
    assert!(events::lost_the_display(gone));
    let old = format!("{gone}x\ny\nz\nDec 21 13:00:00 pc portal[1]: cannot open settings file\n");
    assert!(!events::lost_the_display(&old), "an old disconnect does not hide a new failure");
    assert!(!events::lost_the_display("Failed to load module\n"));

    let gone_owned = gone.to_string();
    let run = move |argv: &[&str]| -> String {
        if argv.first() == Some(&"journalctl") { gone_owned.clone() } else { String::new() }
    };
    let env = sys_env(&run, true);
    assert!(events::event_from_journal(&unitfail("xdg-desktop-portal-gtk.service", true, "exit-code"), &env).is_none());
    // the same text in a system service is still reported (no desktop session ends under it)
    assert!(events::event_from_journal(&unitfail("some-daemon.service", false, "exit-code"), &env).is_some());
}
