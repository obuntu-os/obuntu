use std::io::Cursor;

use obuntu_ai_core::cli::{error_text, parse_output, BackendError};
use obuntu_ai_core::stream::{parse_watch_line, StreamItem, WatchReader};
use obuntu_ai_core::theme::{contrast, parse_hex, Palette};
use obuntu_ai_core::usage::{fmt_duration, parse_usage};
use obuntu_ai_core::*;
use serde_json::json;

#[test]
fn thread_list_parses_and_tolerates_odd_types() {
    let s = r#"[
      {"id":"t1","title":"Fix login","project":"/home/u/src/app","provider":"claude","account":"claude@work",
       "model":"sonnet","status":"running","updated_at":"2026-12-15T10:00:00Z","sandbox":"worktree","needs_user":false},
      {"id":42,"title":null,"project":"","status":"done","sandbox":false,"needs_user":"review 2 changed files","pinned":{"provider":"claude-sub","label":"Claude · Work"},"extra":"ignored"},
      {}
    ]"#;
    let v: Vec<ThreadSummary> = parse_output(s).unwrap();
    assert_eq!(v.len(), 3);
    assert_eq!(v[0].sandbox, Sandbox::Isolated("worktree".into()));
    assert_eq!(v[0].project_name(), "app");
    assert_eq!(v[0].status_class(), StatusClass::Working);
    assert_eq!(v[1].id, "42");
    assert_eq!(v[1].display_title(), "Untitled");
    assert_eq!(v[1].sandbox, Sandbox::Direct);
    assert!(v[1].needs_user.on);
    assert_eq!(v[1].needs_user.reason, "review 2 changed files");
    assert!(v[1].pinned.on);
    assert_eq!(v[1].pinned.label, "Claude · Work");
    assert!(!v[0].pinned.on);
    assert_eq!(v[1].status_class(), StatusClass::NeedsYou);
    assert_eq!(v[1].project_name(), "No folder");
    assert_eq!(v[2].status_class(), StatusClass::Idle);
}

#[test]
fn thread_show_with_events() {
    let s = json!({
        "id":"t1","title":"x","project":"/p","status":"done","sandbox":true,
        "events":[
            {"seq":1,"ts":"2026-12-15T10:00:00Z","kind":"user","text":"hi","data":null},
            {"seq":"2","ts":1765792800,"kind":"swap","text":"",
             "data":{"from":{"provider":"claude","account":"Work","model":"opus"},"to":"codex","reason":"Claude limit used up"}},
            {"seq":3,"kind":"diff","data":{"files":[{"path":"a.rs","status":"modified","patch":"--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-x\n+y\n+z\n"}]}},
            {"seq":4,"kind":"brand_new_kind","text":"future"}
        ]
    }).to_string();
    let t: Thread = parse_output(&s).unwrap();
    assert_eq!(t.summary.id, "t1");
    assert!(t.summary.sandbox.is_isolated());
    assert_eq!(t.events.len(), 4);
    assert_eq!(t.events[1].seq, 2);
    assert_eq!(t.events[1].ts, "1765792800");
    let (from, to, why) = t.events[1].swap().unwrap();
    assert_eq!(from.label(), "claude · Work · opus");
    assert_eq!(to.label(), "codex");
    assert_eq!(why, "Claude limit used up");
    let files = t.events[2].diff_files();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].counts(), (2, 1));
    let swap2 = Event { kind: EventKind::Swap, data: json!({"frm":"claude-sub@work","to":"codex-sub","model":"gpt-5","how":"native"}), ..Default::default() };
    let (f2, t2, _) = swap2.swap().unwrap();
    assert_eq!(f2.label(), "claude-sub@work");
    assert_eq!(t2.label(), "codex-sub · gpt-5");
    assert_eq!(t.events[3].kind, EventKind::Other("brand_new_kind".into()));
    // Round trip keeps the contract's field names.
    let back = serde_json::to_value(&t).unwrap();
    assert_eq!(back["events"][1]["kind"], "swap");
    assert_eq!(back["id"], "t1");
}

#[test]
fn diff_text_split_into_files() {
    let patch = "diff --git a/x.txt b/x.txt\n--- a/x.txt\n+++ b/x.txt\n@@ -1 +1 @@\n-a\n+b\n\
                 diff --git a/new.rs b/new.rs\nnew file mode 100644\n--- /dev/null\n+++ b/new.rs\n@@ -0,0 +1 @@\n+fn main(){}\n";
    let ev = Event { kind: EventKind::Diff, text: patch.into(), ..Default::default() };
    let f = ev.diff_files();
    assert_eq!(f.len(), 2);
    assert_eq!(f[0].path, "x.txt");
    assert_eq!(f[1].path, "new.rs");
    assert_eq!(f[1].status, "added");
    let d: Diff = parse_output(r#"{"files":[{"path":"a","status":"deleted","patch":"","add":0,"del":12}],"truncated":true}"#).unwrap();
    assert_eq!(d.files[0].status, "deleted");
    assert_eq!(d.files[0].counts(), (0, 12));
    assert!(d.truncated);
}

#[test]
fn errors_are_plain_english() {
    let e = parse_output::<Vec<ThreadSummary>>(r#"{"error":"No such thread"}"#).unwrap_err();
    assert_eq!(e, BackendError::Failed("No such thread".into()));
    assert!(matches!(parse_output::<Vec<ThreadSummary>>("Traceback..."), Err(BackendError::BadOutput(_))));
    assert_eq!(error_text("", "boom\nlast line\n"), "last line");
    assert_eq!(error_text(r#"{"error":"quota"}"#, ""), "quota");
    let msg = BackendError::NotInstalled("obuntu-ai".into()).to_string();
    assert!(msg.contains("isn't installed"));
}

#[test]
fn watch_stream_lines() {
    let input = "\n{\"thread_id\":\"t1\",\"event\":{\"seq\":5,\"kind\":\"assistant\",\"text\":\"hello\"}}\n\
                 not json\n{\"event\":{}}\n{\"thread_id\":\"t2\",\"event\":{\"kind\":\"needs_user\",\"text\":\"Approve?\"}}\n";
    let items: Vec<StreamItem> = WatchReader::new(Cursor::new(input)).collect();
    assert_eq!(items.len(), 4);
    match &items[0] {
        StreamItem::Line(w) => {
            assert_eq!(w.thread_id, "t1");
            assert_eq!(w.event.seq, 5);
            assert_eq!(w.event.kind, EventKind::Assistant);
        }
        _ => panic!(),
    }
    assert!(matches!(items[1], StreamItem::Bad(_)));
    assert!(matches!(items[2], StreamItem::Bad(_)));
    assert!(matches!(&items[3], StreamItem::Line(w) if w.event.kind == EventKind::NeedsUser));
    assert_eq!(parse_watch_line("   "), None);
}

#[test]
fn usage_paid_chips_one_per_account() {
    let v = json!({"generated_at":"x","providers":[
        {"id":"claude-sub","short":"Claude","remaining_pct":62.0,"resets_in":12000,"exact":true,
         "account":{"id":"claude","label":"Default","default":true},"paid":true,"level":"ok","available":true},
        {"id":"claude-sub@work","short":"Claude · Work","remaining_pct":8.0,"resets_in":600,
         "account":{"id":"claude@work","label":"Work","default":false},"paid":true,"available":true},
        {"id":"codex-sub@home","short":"Codex","account":{"label":"Home","default":false},"remaining_pct":null,"available":false},
        {"id":"ollama","kind":"local","paid":false,"remaining_pct":null}
    ]});
    let c = parse_usage(&v);
    assert_eq!(c.len(), 3);
    assert_eq!(c[0].label, "Claude");
    assert_eq!(c[0].summary(), "62% · resets 3h 20m");
    assert_eq!(c[1].label, "Claude · Work");
    assert_eq!(c[1].level, "critical");
    assert_eq!(c[1].summary(), "~8% · resets 10m");
    assert_eq!(c[2].label, "Codex · Home");
    assert_eq!(c[2].summary(), "signed out");
    assert_eq!(parse_usage(&json!([{"id":"a","remaining_pct":50}])).len(), 1);
    assert_eq!(fmt_duration(30), "now");
    assert_eq!(fmt_duration(2 * 86400 + 3600 * 4), "2d 4h");
}

#[test]
fn route_flags() {
    assert_eq!(Route::auto().flags(true), vec!["--provider", "auto"]);
    assert!(Route::auto().flags(false).is_empty());
    let r = Route { provider: Some("claude".into()), account: Some("claude@work".into()), model: Some(" ".into()) };
    assert_eq!(r.flags(false), vec!["--provider", "claude", "--account", "claude@work"]);
}

#[test]
fn theme_palette() {
    assert_eq!(parse_hex("#0b0e14"), Some(0x0b0e14));
    assert_eq!(parse_hex("fff"), Some(0xffffff));
    assert_eq!(parse_hex("#ff112233"), Some(0x112233));
    assert_eq!(parse_hex("nope"), None);
    let d = Palette::from_values(None, None);
    assert_eq!(d.bg, 0x0b0e14);
    let sh = json!({"appearance":"light","colors":{"bg":"#ffffff","fg":"#111111","muted":"#eeeeee","accent":"#123456"}});
    let ap = json!({"ui_font":"Cantarell"});
    let p = Palette::from_values(Some(&sh), Some(&ap));
    assert!(!p.dark);
    assert_eq!(p.accent, 0x123456);
    assert_eq!(p.font, "Cantarell");
    assert_eq!(p.mono, "JetBrains Mono");
    assert!(contrast(p.muted, p.bg) >= 4.5, "muted is nudged to be readable");
}

#[test]
fn timestamps() {
    assert_eq!(parse_ts("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(parse_ts("2026-12-15T16:40:00Z"), Some(1797352800));
    assert_eq!(parse_ts("2026-12-15T17:40:00.123+01:00"), Some(1797352800));
    assert_eq!(parse_ts("1765792800"), Some(1765792800));
    assert_eq!(parse_ts("yesterday"), None);
    assert_eq!(age("2026-12-15T16:40:00Z", 1797352800 + 7200), "2h");
    assert_eq!(age("", 0), "");
}

#[test]
fn provider_choices() {
    let v: Vec<ProviderChoice> = parse_output(r#"[{"id":"claude-sub@work","provider":"claude-sub","account":"claude@work",
        "account_label":"Work","label":"Claude · Work","ready":false,"why":"5-hour limit used up","limited":true,
        "remaining_pct":0,"plan":"max","capacity":2,"running":0,"slots":2,"model":"sonnet"},
        {"id":"ollama","provider":"ollama","account":null,"label":"Ollama","ready":true,"remaining_pct":null}]"#).unwrap();
    assert_eq!(v[0].family(), "claude");
    assert!(v[0].limited && !v[0].ready);
    assert_eq!(v[0].remaining_pct, Some(0.0));
    assert!(v[1].is_local());
    assert_eq!(v[1].account, "");
}

#[test]
fn orchestration_fields_parse_and_older_backends_still_work() {
    let v = r#"[{"id":"a","title":"Release","project":"/work/app","status":"waiting","state":"waiting","group":"Release 2",
        "children":["b","c"],"tier":"off","tokens":{"in":1200,"out":300,"estimated":false},
        "tokens_total":{"in":5000,"out":1500,"estimated":true},"queued":1,"archived":false,"provider_label":"Claude Code","model":"sonnet"},
        {"id":"b","title":"Notes","project":"/work/app","status":"running","state":"running","parent":"a","group":"Release 2","model":"haiku",
         "tokens":{"in":900,"out":100}},
        {"id":"old","title":"Plain","project":"/work/other","status":"done"}]"#;
    let t: Vec<ThreadSummary> = serde_json::from_str(v).unwrap();
    assert_eq!(t[0].children, vec!["b", "c"]);
    assert_eq!(t[0].state_class(), StatusClass::Waiting);
    assert_eq!(t[0].state_label(), "Waiting for sub-threads");
    assert_eq!(t[0].tokens.label(), "1.5k tokens");
    assert_eq!(t[0].tokens_total.label(), "~6.5k tokens");
    assert_eq!(t[0].detail_line(), "Claude Code · sonnet · ~6.5k tokens");
    assert_eq!(t[0].queued, 1);
    assert_eq!(t[1].state_class(), StatusClass::Working);
    assert_eq!(t[1].parent, "a");
    // a backend without the new fields: same behaviour as before
    assert_eq!(t[2].state, "");
    assert_eq!(t[2].state_class(), StatusClass::Done);
    assert_eq!(t[2].tokens.label(), "");
    assert!(t[2].children.is_empty());
}

#[test]
fn token_counts_read_nicely() {
    let c = |i, o, e| TokenCount { input: i, out: o, estimated: e };
    assert_eq!(c(0, 0, false).label(), "");
    assert_eq!(c(400, 99, false).label(), "499 tokens");
    assert_eq!(c(15_000, 2_000, false).label(), "17k tokens");
    assert_eq!(c(1_000_000, 234_000, true).label(), "~1.2M tokens");
}

#[test]
fn thread_tree_nests_sub_threads_under_their_parent_and_groups() {
    let t = |id: &str, parent: &str, group: &str, project: &str, upd: &str, status: &str, state: &str| ThreadSummary {
        id: id.into(), parent: parent.into(), group: group.into(), project: project.into(), updated_at: upd.into(),
        status: status.into(), state: state.into(), ..Default::default()
    };
    let list = vec![
        t("p", "", "", "/work/app", "2026-03-01T10:00:00Z", "waiting", "waiting"),
        t("c1", "p", "", "/work/app", "2026-03-01T10:05:00Z", "running", "running"),
        t("g1", "c1", "", "/work/app", "2026-03-01T10:06:00Z", "done", "done"),
        t("c2", "p", "", "/work/app", "2026-03-01T10:07:00Z", "done", "done"),
        t("x", "", "Release", "/work/other", "2026-03-02T09:00:00Z", "done", "done"),
        t("orphan", "gone", "", "/work/app", "2026-02-01T09:00:00Z", "done", "done"),
    ];
    let rows = thread_tree(&list);
    let shape: Vec<String> = rows
        .iter()
        .map(|r| match r {
            TreeRow::Group { name, count, running, .. } => format!("G {name} {count}/{running}"),
            TreeRow::Thread { index, depth } => format!("{}{}", "-".repeat(*depth), list[*index].id),
        })
        .collect();
    // the group named by you first (newest), then the project; children nested in order; orphans stay top level
    assert_eq!(shape, ["G Release 1/0", "x", "G /work/app 5/1", "p", "-c1", "--g1", "-c2", "orphan"]);
}

#[test]
fn child_events_and_import_lists() {
    let e: Event = serde_json::from_str(r#"{"seq":3,"ts":"2026-03-01T10:00:00Z","kind":"child","text":"Sub-thread done","data":{"child":"b"}}"#).unwrap();
    assert_eq!(e.kind, EventKind::Child);
    let l: ImportList = serde_json::from_str(
        r#"{"source":"claude","label":"Claude Code","found":true,"sessions":[{"id":"s1","title":"Fix login","project":"/w/a","updated":"2026-03-01T10:00:00Z","messages":12,"imported":false,"model":"m"},
            {"id":"s2","title":"Old","imported":true}]}"#,
    )
    .unwrap();
    assert_eq!(l.sessions.len(), 2);
    assert_eq!((l.sessions[0].messages, l.sessions[1].imported), (12, true));
    assert_eq!(IMPORT_SOURCES.iter().map(|s| s.0).collect::<Vec<_>>(), ["claude", "codex", "gemini", "grok", "opencode"]);
}
