//! End-to-end contract test against the dev mock backend (dev/obuntu-ai).
//! Needs python3; skipped when it's missing.

use std::io::BufReader;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use obuntu_ai_core::cli::{Backend, BackendError};
use obuntu_ai_core::stream::{StreamItem, WatchReader};
use obuntu_ai_core::*;

/// The mock's state dir comes from the environment, which is per process:
/// tests that use it take this lock so they never share or race on it.
static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn mock(tag: &str) -> Option<(Backend, PathBuf)> {
    if std::process::Command::new("python3").arg("-c").arg("pass").status().map(|s| !s.success()).unwrap_or(true) {
        eprintln!("python3 missing: skipping mock backend test");
        return None;
    }
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("dev");
    let state = std::env::temp_dir().join(format!("obuntu-ai-mock-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    std::env::set_var("OBUNTU_AI_MOCK_DIR", &state);
    let b = Backend {
        ai_bin: dev.join("obuntu-ai").display().to_string(),
        usage_bin: dev.join("obuntu-ai-usage").display().to_string(),
        accounts_bin: dev.join("obuntu-ai-accounts").display().to_string(),
    };
    Some((b, state))
}

#[test]
fn mock_contract_round_trip() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some((b, state)) = mock("rt") else { return };
    let list = b.list_threads().unwrap();
    assert_eq!(list.len(), 4);
    assert!(list.iter().any(|t| t.needs_user.on && t.pinned.on));
    let done = list.iter().find(|t| t.id == "th-7f3a").unwrap();
    assert!(done.sandbox.is_isolated());

    let t = b.show_thread("th-7f3a").unwrap();
    assert!(t.events.iter().any(|e| e.kind == EventKind::Swap && e.swap().unwrap().1.label().contains("Codex")));
    let diff_ev = t.events.iter().find(|e| e.kind == EventKind::Diff).unwrap();
    assert_eq!(diff_ev.diff_files().len(), 2);
    assert_eq!(b.diff("th-7f3a").unwrap().files.len(), 2);

    let dir = std::env::temp_dir();
    let n = b.new_thread(&dir.display().to_string(), "Rename the helper\nand fix tests", &Route::auto(), true).unwrap();
    let t = b.show_thread(&n.id).unwrap();
    assert_eq!(t.summary.title, "Rename the helper");
    assert_eq!(t.events[0].text, "Rename the helper\nand fix tests", "prompt goes via stdin intact");
    assert!(t.summary.sandbox.is_isolated());

    b.send(&n.id, "also update the docs").unwrap();
    let r = Route { provider: Some("codex-sub".into()), account: Some("codex".into()), model: None };
    b.switch(&n.id, &r).unwrap();
    b.pin(&n.id, &r).unwrap();
    assert!(b.list_threads().unwrap().iter().find(|x| x.id == n.id).unwrap().pinned.on);
    b.unpin(&n.id).unwrap();
    for v in ["stop", "apply", "discard"] {
        b.simple(v, &n.id).unwrap();
    }
    b.simple("delete", &n.id).unwrap();
    match b.show_thread(&n.id) {
        Err(BackendError::Failed(m)) => assert!(m.contains("No thread")),
        other => panic!("{other:?}"),
    }
    assert!(!b.providers().unwrap().is_empty());
    assert_eq!(b.accounts().unwrap().len(), 7);
    let chips = obuntu_ai_core::usage::parse_usage(&b.usage_raw().unwrap());
    assert_eq!(chips.len(), 4, "local engines are not paid");
    let _ = std::fs::remove_dir_all(state);
}

#[test]
fn mock_watch_stream_delivers_new_events() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some((b, state)) = mock("watch") else { return };
    b.list_threads().unwrap(); // creates the demo state
    let mut child = b.watch().unwrap();
    let out = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for item in WatchReader::new(BufReader::new(out)) {
            if tx.send(item).is_err() {
                break;
            }
        }
    });
    std::thread::sleep(Duration::from_millis(700));
    b.send("th-21c9", "the code is 123456").unwrap();
    let mut got = Vec::new();
    while let Ok(StreamItem::Line(w)) = rx.recv_timeout(Duration::from_secs(5)) {
        got.push(w);
        if got.len() >= 2 {
            break;
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(got.len(), 2, "user + assistant events streamed");
    assert!(got.iter().all(|w| w.thread_id == "th-21c9"));
    assert_eq!(got[0].event.kind, EventKind::User);
    assert_eq!(got[1].event.kind, EventKind::Assistant);
    let _ = std::fs::remove_dir_all(state);
}

#[test]
fn missing_backend_is_a_clear_error() {
    let b = Backend { ai_bin: "/nonexistent/obuntu-ai".into(), usage_bin: "/nonexistent/u".into(), accounts_bin: "/nonexistent/a".into() };
    match b.list_threads() {
        Err(e @ BackendError::NotInstalled(_)) => assert!(e.to_string().contains("isn't installed")),
        other => panic!("{other:?}"),
    }
    assert!(matches!(b.watch(), Err(BackendError::NotInstalled(_))));
}


#[test]
fn mock_orchestration_and_import() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Some((b, state)) = mock("orch") else { return };
    let parent = "th-7f3a";
    let c = b.delegate(parent, "update the changelog", "small").unwrap();
    assert!(!c.id.is_empty());
    let list = b.list_threads().unwrap();
    let kid = list.iter().find(|t| t.id == c.id).unwrap();
    assert_eq!(kid.parent, parent);
    assert_eq!(kid.tier, "small");
    assert!(list.iter().find(|t| t.id == parent).unwrap().children.contains(&c.id));
    let rows = thread_tree(&list);
    let pos = |id: &str| rows.iter().position(|r| matches!(r, TreeRow::Thread { index, .. } if list[*index].id == id)).unwrap();
    assert_eq!(pos(&c.id), pos(parent) + 1, "the sub-thread is listed right under its parent");
    b.queue_or_steer("queue", parent, "and the docs").unwrap();
    b.queue_or_steer("steer", parent, "actually stop").unwrap();
    b.set_group(parent, "Release").unwrap();
    assert_eq!(b.list_threads().unwrap().iter().find(|t| t.id == parent).unwrap().group, "Release");
    b.orchestrate("cancel", parent).unwrap();
    assert_eq!(b.show_thread(&c.id).unwrap().summary.status, "stopped");
    b.orchestrate("settle", c.id.as_str()).unwrap();
    assert!(b.list_threads().unwrap().iter().all(|t| t.id != c.id), "settled threads leave the list");

    let l = b.import_list("claude").unwrap();
    assert_eq!(l.sessions.len(), 2);
    assert!(!l.sessions[0].imported);
    let r = b.import_sessions("claude", &["imp-1".to_string()]).unwrap();
    assert_eq!(r.imported.len(), 1);
    assert!(b.import_list("claude").unwrap().sessions[0].imported);
    let _ = std::fs::remove_dir_all(state);
}
