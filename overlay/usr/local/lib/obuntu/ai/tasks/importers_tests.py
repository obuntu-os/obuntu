#!/usr/bin/env python3
"""Offline tests for importing sessions from other AI CLIs (ai.tasks.importers).

Every session here is FAKE and lives in a throwaway folder made by the test; the tests never
look at the real ~/.claude, ~/.codex, ~/.gemini, ~/.grok or ~/.local/share/opencode, and never
call a real AI. They check: the preview, the import (title, project, messages, timestamps,
provider, tokens), that secrets are redacted, that tool output is left out, that nothing in
the CLI's folder is ever changed, and the `obuntu-ai threads import` command.

Run:  python3 -m unittest -q ai.tasks.importers_tests   (from lib/obuntu)
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import contextlib
import hashlib
import io
import json
import os
import pathlib
import sys
import unittest

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1]))
from ai.tasks import tasks_tests as tt  # noqa: E402  (throwaway HOME, PATH, stubs)
from ai.tasks import cli as at  # noqa: E402
from ai.tasks import importers as imp  # noqa: E402
from ai.tasks import store  # noqa: E402

KEY = "sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789"
XAI = "xai-abcdefghijklmnopqrstuvwxyz012345"
SECRETS = [KEY, XAI, "AKIAABCDEFGHIJKLMNOP", "hunter2hunter2", "ghp_abcdefghijklmnopqrstuvwxyz0123"]


def jl(path: pathlib.Path, rows) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("\n".join(json.dumps(r) for r in rows) + "\n")


def snapshot(root: pathlib.Path) -> dict[str, tuple[str, float]]:
    return {str(p.relative_to(root)): (hashlib.sha256(p.read_bytes()).hexdigest(), p.stat().st_mtime)
            for p in sorted(root.rglob("*")) if p.is_file()}


class Fake:
    """Builds fake session folders for each CLI under a temp root."""

    def __init__(self, base: pathlib.Path):
        self.base = base

    def claude(self) -> pathlib.Path:
        r = self.base / "claude"
        jl(r / "projects/-work-app/aaaa1111-0000-0000-0000-000000000001.jsonl", [
            {"type": "summary", "summary": "Fix the login bug"},
            {"type": "user", "sessionId": "aaaa1111-0000-0000-0000-000000000001", "cwd": "/work/app",
             "timestamp": "2026-03-01T10:00:00.000Z",
             "message": {"role": "user", "content": f"fix login, my key is {KEY} and PASSWORD=hunter2hunter2"}},
            {"type": "assistant", "cwd": "/work/app", "timestamp": "2026-03-01T10:00:05.000Z",
             "message": {"id": "m1", "role": "assistant", "model": "claude-sonnet-x",
                         "usage": {"input_tokens": 100, "cache_creation_input_tokens": 20, "output_tokens": 30},
                         "content": [{"type": "text", "text": "Looking at it."},
                                     {"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "/work/app/a.py"}}]}},
            {"type": "user", "timestamp": "2026-03-01T10:00:06.000Z",
             "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t1",
                                                      "content": f"file contents with secret {XAI}"}]}},
            {"type": "assistant", "timestamp": "2026-03-01T10:00:09.000Z",
             "message": {"id": "m1", "role": "assistant", "model": "claude-sonnet-x",
                         "usage": {"input_tokens": 100, "cache_creation_input_tokens": 20, "output_tokens": 30},
                         "content": [{"type": "text", "text": "Fixed: the token check was inverted."}]}},
            {"type": "user", "isMeta": True, "message": {"role": "user", "content": "<command-name>/x</command-name>"}},
            {"type": "user", "timestamp": "2026-03-01T10:01:00.000Z",
             "message": {"role": "user", "content": "thanks"}},
        ])
        jl(r / "projects/-work-other/bbbb2222.jsonl", [
            {"type": "user", "sessionId": "bbbb2222", "cwd": "/work/other", "timestamp": "2026-02-01T09:00:00Z",
             "message": {"role": "user", "content": "explain the build"}},
            {"type": "assistant", "timestamp": "2026-02-01T09:00:03Z",
             "message": {"id": "z", "role": "assistant", "content": "It uses make."}},
        ])
        return r

    def codex(self) -> pathlib.Path:
        r = self.base / "codex"
        jl(r / "sessions/2026/03/02/rollout-2026-03-02T11-00-00-cccc3333-0000-0000-0000-000000000003.jsonl", [
            {"timestamp": "2026-03-02T11:00:00Z", "type": "session_meta",
             "payload": {"id": "cccc3333-0000-0000-0000-000000000003", "cwd": "/work/app", "originator": "codex_cli_rs"}},
            {"timestamp": "2026-03-02T11:00:01Z", "type": "response_item",
             "payload": {"type": "message", "role": "user",
                         "content": [{"type": "input_text", "text": "<environment_context>cwd=/work/app</environment_context>"}]}},
            {"timestamp": "2026-03-02T11:00:02Z", "type": "response_item",
             "payload": {"type": "message", "role": "user",
                         "content": [{"type": "input_text", "text": f"add a --verbose flag; export OPENAI_API_KEY={KEY}"}]}},
            {"timestamp": "2026-03-02T11:00:03Z", "type": "turn_context", "payload": {"cwd": "/work/app", "model": "gpt-x"}},
            {"timestamp": "2026-03-02T11:00:09Z", "type": "response_item",
             "payload": {"type": "function_call", "name": "shell", "arguments": "{\"command\":[\"ls\"]}"}},
            {"timestamp": "2026-03-02T11:00:12Z", "type": "response_item",
             "payload": {"type": "message", "role": "assistant",
                         "content": [{"type": "output_text", "text": "Added the flag in cli.py."}]}},
            {"timestamp": "2026-03-02T11:00:13Z", "type": "event_msg",
             "payload": {"type": "token_count", "info": {"total_token_usage": {"input_tokens": 500, "output_tokens": 90, "total_tokens": 590}}}},
        ])
        # older format: no wrapper
        jl(r / "sessions/2025/08/01/rollout-2025-08-01T10-00-00-dddd4444.jsonl", [
            {"id": "dddd4444", "timestamp": "2025-08-01T10:00:00Z", "instructions": "be helpful"},
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "old question"}]},
            {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "old answer"}]},
        ])
        return r

    def gemini(self) -> pathlib.Path:
        r = self.base / "gemini"
        d = r / "tmp/abc123hash/chats"
        d.mkdir(parents=True)
        (r / "tmp/abc123hash/.project_root").write_text("/work/app\n")
        (d / "session-2026-03-03T09-00-eeee5555.json").write_text(json.dumps({
            "sessionId": "eeee5555", "projectHash": "abc123hash", "startTime": "2026-03-03T09:00:00Z",
            "lastUpdated": "2026-03-03T09:05:00Z",
            "messages": [
                {"id": "1", "timestamp": "2026-03-03T09:00:01Z", "type": "user", "content": "list the todos"},
                {"id": "2", "timestamp": "2026-03-03T09:00:04Z", "type": "gemini", "content": "Three todos found.",
                 "model": "gemini-2.5-pro", "tokens": {"input": 300, "output": 40, "total": 340}},
                {"id": "3", "timestamp": "2026-03-03T09:00:05Z", "type": "info", "content": "Update available"},
                {"id": "4", "timestamp": "2026-03-03T09:00:06Z", "type": "user",
                 "content": [{"text": f"use token {KEY}"}]},
            ]}))
        return r

    def grok(self) -> pathlib.Path:
        r = self.base / "grok"
        s = r / "sessions/%2Fwork%2Fapp/019a0000-1111-7222-8333-444455556666"
        s.mkdir(parents=True)
        (s / "summary.json").write_text(json.dumps({
            "info": {"session_id": "019a0000-1111-7222-8333-444455556666", "cwd": "/work/app"},
            "generated_title": "Refactor the parser", "created_at": "2026-03-04T08:00:00Z",
            "updated_at": "2026-03-04T08:10:00Z", "current_model_id": "grok-4.6", "num_messages": 6}))
        (s / "signals.json").write_text(json.dumps({"tokens": {"input_tokens": 700, "output_tokens": 120}}))
        upd = lambda kind, text, ts: {"timestamp": ts, "method": "session/update", "params": {
            "sessionId": "x", "update": {"sessionUpdate": kind, "content": {"type": "text", "text": text}}}}
        jl(s / "updates.jsonl", [
            upd("user_message_chunk", "refactor ", 1772611201), upd("user_message_chunk", "the parser", 1772611201),
            upd("agent_thought_chunk", "thinking secretly", 1772611202),
            {"timestamp": 1772611203, "method": "session/update",
             "params": {"update": {"sessionUpdate": "tool_call", "title": "read_file"}}},
            upd("agent_message_chunk", "Done, ", 1772611210), upd("agent_message_chunk", f"key was {XAI}", 1772611211),
        ])
        return r

    def opencode(self) -> pathlib.Path:
        r = self.base / "opencode"
        st = r / "storage"
        (st / "session/proj1").mkdir(parents=True)
        (st / "session/proj1/ses_001.json").write_text(json.dumps({
            "id": "ses_001", "projectID": "proj1", "directory": "/work/app", "title": "Add dark mode",
            "time": {"created": 1772700000000, "updated": 1772700300000}}))
        for mid, role, t, txt, extra in (("msg_a", "user", 1772700001000, "add dark mode", {}),
                                         ("msg_b", "assistant", 1772700005000, "Added a theme switch.",
                                          {"modelID": "some-model", "tokens": {"input": 50, "output": 10}})):
            (st / f"message/ses_001").mkdir(parents=True, exist_ok=True)
            (st / f"message/ses_001/{mid}.json").write_text(json.dumps({"id": mid, "sessionID": "ses_001", "role": role,
                                                                       "time": {"created": t}, **extra}))
            (st / f"part/{mid}").mkdir(parents=True, exist_ok=True)
            (st / f"part/{mid}/prt_1.json").write_text(json.dumps({"id": "prt_1", "type": "text", "text": txt}))
            (st / f"part/{mid}/prt_0.json").write_text(json.dumps({"id": "prt_0", "type": "tool", "text": "ignored"}))
        return r


class Base(tt.Base):
    def setUp(self):
        super().setUp()
        self.fake = Fake(pathlib.Path(tt._TMP) / "fake-clis")
        import shutil
        shutil.rmtree(self.fake.base, ignore_errors=True)
        self.fake.base.mkdir(parents=True)

    def cli(self, *argv):
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = at.main(list(argv))
        return rc, json.loads(buf.getvalue() or "null")


class Preview(Base):
    def test_lists_every_cli_without_message_text(self):
        for src, root in (("claude", self.fake.claude()), ("codex", self.fake.codex()), ("gemini", self.fake.gemini()),
                          ("grok", self.fake.grok()), ("opencode", self.fake.opencode())):
            rows = imp.list_sessions(src, root=str(root))
            self.assertTrue(rows, src)
            for r in rows:
                self.assertEqual(r["provider"], imp.PROVIDER[src])
                self.assertFalse(r["imported"])
                self.assertTrue(r["title"] and r["updated"] and r["messages"] >= 1, (src, r))
                self.assertLessEqual(len(r["title"]), 80)
                for s in SECRETS:
                    self.assertNotIn(s, json.dumps(r))

    def test_claude_preview_fields(self):
        rows = {r["id"]: r for r in imp.list_sessions("claude", root=str(self.fake.claude()))}
        r = rows["aaaa1111-0000-0000-0000-000000000001"]
        self.assertEqual((r["title"], r["project"]), ("Fix the login bug", "/work/app"))
        self.assertEqual(r["started"][:10], "2026-03-01")

    def test_project_filter_and_limit(self):
        root = str(self.fake.claude())
        self.assertEqual([r["project"] for r in imp.list_sessions("claude", root=root, project="/work/other")],
                         ["/work/other"])
        self.assertEqual(len(imp.list_sessions("claude", root=root, limit=1)), 1)

    def test_missing_cli_folder_is_empty_not_an_error(self):
        self.assertEqual(imp.list_sessions("grok", root=str(self.fake.base / "nothing")), [])

    def test_unreadable_session_is_skipped(self):
        r = self.fake.claude()
        (r / "projects/-work-app/broken.jsonl").write_text("not json\n{oops\n")
        rows = imp.list_sessions("claude", root=str(r))
        self.assertEqual(len(rows), 3)                         # the broken one lists as an empty session...
        with self.assertRaises(ValueError):
            imp.import_session("claude", "broken", root=str(r))   # ...and can't be imported


class Import(Base):
    def imp(self, src, sid, root):
        out = imp.import_session(src, sid, root=str(root))
        return out, store.load(out["id"])

    def test_claude(self):
        out, t = self.imp("claude", "aaaa1111-0000-0000-0000-000000000001", self.fake.claude())
        self.assertEqual((t["title"], t["project"], t["status"], t["provider"], t["model"]),
                         ("Fix the login bug", "/work/app", "done", "claude-sub", "claude-sonnet-x"))
        msgs = [(e["kind"], e["text"]) for e in t["events"] if e["kind"] in ("user", "assistant")]
        self.assertEqual([m[0] for m in msgs], ["user", "assistant", "user"])
        self.assertEqual(msgs[1][1], "Looking at it.\nFixed: the token check was inverted.")   # one reply, two lines
        self.assertEqual(msgs[2][1], "thanks")
        self.assertEqual(t["events"][0]["ts"][:19], "2026-03-01T10:00:00")
        self.assertEqual(t["tokens"], {"in": 120, "out": 30, "estimated": False})           # counted once
        self.assertEqual(t["imported"]["from"], "claude")
        self.assertEqual(at.public(t)["imported"]["label"], "Claude Code")

    def test_codex_new_and_old_formats(self):
        root = self.fake.codex()
        rows = {r["id"].split("-")[-1]: r["id"] for r in imp.list_sessions("codex", root=str(root))}
        out, t = self.imp("codex", rows["000000000003"], root)
        users = [e["text"] for e in t["events"] if e["kind"] == "user"]
        self.assertEqual(len(users), 1)                                    # the environment block is not a message
        self.assertTrue(users[0].startswith("add a --verbose flag"))
        self.assertEqual((t["project"], t["model"], t["provider"]), ("/work/app", "gpt-x", "codex-sub"))
        self.assertEqual(t["tokens"]["in"], 500)
        out, t = self.imp("codex", rows["dddd4444"], root)
        self.assertEqual([e["text"] for e in t["events"] if e["kind"] in ("user", "assistant")],
                         ["old question", "old answer"])

    def test_gemini(self):
        out, t = self.imp("gemini", "session-2026-03-03T09-00-eeee5555", self.fake.gemini())
        self.assertEqual((t["project"], t["model"], t["provider"]), ("/work/app", "gemini-2.5-pro", "gemini-sub"))
        self.assertEqual([e["kind"] for e in t["events"]], ["user", "assistant", "user"])   # "info" lines dropped
        self.assertEqual(t["tokens"]["in"], 300)

    def test_grok(self):
        out, t = self.imp("grok", "019a0000-1111-7222-8333-444455556666", self.fake.grok())
        self.assertEqual((t["title"], t["project"], t["model"], t["provider"]),
                         ("Refactor the parser", "/work/app", "grok-4.6", "grok-sub"))
        self.assertEqual([(e["kind"], e["text"][:12]) for e in t["events"]],
                         [("user", "refactor the"), ("assistant", "Done, key wa")])
        self.assertEqual(t["tokens"]["out"], 120)
        self.assertNotIn("thinking secretly", json.dumps(t))

    def test_opencode(self):
        out, t = self.imp("opencode", "ses_001", self.fake.opencode())
        self.assertEqual((t["title"], t["project"], t["model"]), ("Add dark mode", "/work/app", "some-model"))
        self.assertEqual([e["text"] for e in t["events"]], ["add dark mode", "Added a theme switch."])
        self.assertEqual(t["tokens"]["in"], 50)
        self.assertNotIn("ignored", json.dumps(t))

    def test_secrets_are_redacted_everywhere(self):
        total = 0
        for src, sid, root in (("claude", "aaaa1111-0000-0000-0000-000000000001", self.fake.claude()),
                               ("gemini", "session-2026-03-03T09-00-eeee5555", self.fake.gemini()),
                               ("grok", "019a0000-1111-7222-8333-444455556666", self.fake.grok())):
            out, t = self.imp(src, sid, root)
            raw = (store.task_dir(t["id"]) / "task.json").read_text()
            for s in SECRETS:
                self.assertNotIn(s, raw, (src, s))
            total += out["redacted"]
        self.assertGreaterEqual(total, 4)
        out, t = self.imp("codex", next(r["id"] for r in imp.list_sessions("codex", root=str(self.fake.codex()))
                                        if r["id"].endswith("0003")), self.fake.codex())
        self.assertNotIn(KEY, json.dumps(t))
        self.assertIn("[redacted]", t["events"][0]["text"])

    def test_tool_output_is_left_out(self):
        out, t = self.imp("claude", "aaaa1111-0000-0000-0000-000000000001", self.fake.claude())
        self.assertNotIn("file contents with secret", json.dumps(t))
        self.assertEqual([e for e in t["events"] if e["kind"] == "tool"], [])

    def test_already_imported_is_marked_and_refused(self):
        root = self.fake.claude()
        self.imp("claude", "aaaa1111-0000-0000-0000-000000000001", root)
        rows = {r["id"]: r for r in imp.list_sessions("claude", root=str(root))}
        self.assertTrue(rows["aaaa1111-0000-0000-0000-000000000001"]["imported"])
        self.assertFalse(rows["bbbb2222"]["imported"])
        with self.assertRaisesRegex(ValueError, "already imported"):
            imp.import_session("claude", "aaaa1111-0000-0000-0000-000000000001", root=str(root))

    def test_imported_thread_lists_orders_and_continues(self):
        root = self.fake.claude()
        self.imp("claude", "bbbb2222", root)                                  # older
        out, t = self.imp("claude", "aaaa1111-0000-0000-0000-000000000001", root)
        rows = at.list_threads()
        self.assertEqual(rows[0]["id"], out["id"])                            # newest conversation first
        self.assertEqual(rows[0]["group"], "Imported")
        self.assertEqual(rows[0]["state"], "done")
        # continue it: the old conversation is replayed as context
        t = store.load(t["id"])
        t["project"] = t["cwd"] = str(self.wd)
        t["workspace_mode"] = "direct"
        store.save(t)
        at.send(t["id"], "now add a test", spawn=False)
        t = self.run_fg(store.load(t["id"]))
        self.assertEqual(t["status"], "done")
        prompt = tt.calls("claude")[-1]["prompt"] + tt.calls("claude")[-1].get("argv", [""])[0]
        self.assertTrue(any("token check was inverted" in c["prompt"] or "--resume" in c["argv"]
                            for c in tt.calls("claude")[-1:]), prompt)


class ReadOnlyAndCli(Base):
    def test_the_cli_folders_are_never_changed(self):
        roots = {"claude": self.fake.claude(), "codex": self.fake.codex(), "gemini": self.fake.gemini(),
                 "grok": self.fake.grok(), "opencode": self.fake.opencode()}
        before = {k: snapshot(r) for k, r in roots.items()}
        for src, root in roots.items():
            rc, out = self.cli("import", "--from", src, "--list", "--root", str(root))
            self.assertEqual(rc, 0)
            rc, out = self.cli("import", "--from", src, "--all", "--root", str(root))
            self.assertEqual((rc, out["failed"]), (0, []))
        for k, r in roots.items():
            self.assertEqual(snapshot(r), before[k], k)                       # same bytes, same mtimes, no new files

    def test_readers_never_open_files_for_writing(self):
        real_open = open
        bad = []

        def spy(file, mode="r", *a, **k):
            if str(file).startswith(str(self.fake.base)) and any(c in mode for c in "wax+"):
                bad.append((file, mode))
            return real_open(file, mode, *a, **k)
        root = self.fake.claude()
        import builtins
        builtins.open = spy
        try:
            imp.run_cli("claude", import_all=True, root=str(root))
        finally:
            builtins.open = real_open
        self.assertEqual(bad, [])

    def test_default_roots_come_from_home_not_a_real_folder(self):
        for src in imp.PROVIDER:
            self.assertTrue(str(imp._roots(src, None)).startswith(os.environ["HOME"]), src)

    def test_cli_list_then_import(self):
        os.environ["CLAUDE_CONFIG_DIR"] = str(self.fake.claude())
        try:
            rc, out = self.cli("import", "--from", "claude", "--list")
            self.assertEqual(rc, 0)
            self.assertEqual(len(out["sessions"]), 2)
            self.assertNotIn("path", out["sessions"][0])
            self.assertEqual(at.list_threads(), [])                           # listing imports nothing
            rc, out = self.cli("import", "--from", "claude")
            self.assertEqual(rc, 1)
            self.assertIn("choose what to import", out["error"])
            rc, out = self.cli("import", "--from", "claude", "--id", "bbbb2222")
            self.assertEqual((rc, len(out["imported"])), (0, 1))
            rc, out = self.cli("import", "--from", "claude", "--all")
            self.assertEqual(len(out["imported"]), 1)                         # only the one not yet imported
            self.assertEqual(len(at.list_threads()), 2)
            rc, out = self.cli("import", "--from", "claude", "--id", "nope")
            self.assertEqual(len(out["failed"]), 1)
        finally:
            os.environ.pop("CLAUDE_CONFIG_DIR", None)

    def test_unknown_source_is_refused(self):
        with self.assertRaises(SystemExit):
            with contextlib.redirect_stderr(io.StringIO()):
                at.main(["import", "--from", "bard", "--list"])

    def test_redact_function(self):
        n = [0]
        s = imp.redact("a Bearer abcdefghijklmnopqrstuvwxyz0123 b\n-----BEGIN RSA PRIVATE KEY-----\nMIIx\n"
                       "-----END RSA PRIVATE KEY-----\nplain text stays", n)
        self.assertEqual(s.count("[redacted]"), 2)
        self.assertIn("plain text stays", s)
        self.assertEqual(n[0], 2)


if __name__ == "__main__":
    unittest.main()
