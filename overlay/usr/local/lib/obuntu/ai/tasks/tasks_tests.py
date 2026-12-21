#!/usr/bin/env python3
"""Offline tests for Obuntu AI threads (ai.tasks): routing across providers, accounts
and plans, slot limits, handoff on limits, context swaps, pin, stop, sandbox diff/apply,
the JSON contract and watch.

Run:  python3 /usr/local/lib/obuntu/ai/tasks/tasks_tests.py
Uses a throwaway HOME and stub `claude` / `codex` / `gemini` / `agy` CLIs on PATH; never
runs a real AI CLI and never touches the network.
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import io
import json
import os
import pathlib
import stat
import subprocess
import sys
import tempfile
import threading
import time
import unittest

_TMP = tempfile.mkdtemp(prefix="obuntu-threads-tests-")
STUBS = pathlib.Path(_TMP) / "stubs"
STUBS.mkdir()
os.environ.update(HOME=_TMP, XDG_STATE_HOME=f"{_TMP}/state", XDG_CACHE_HOME=f"{_TMP}/cache",
                  XDG_CONFIG_HOME=f"{_TMP}/config", XDG_DATA_HOME=f"{_TMP}/data", XDG_RUNTIME_DIR=f"{_TMP}/run",
                  PATH=f"{STUBS}:/usr/bin:/bin", OBUNTU_AI_TASKS_SCOPE="0", OBUNTU_AI_TASKS_POLL="0.2",
                  OBUNTU_AI_TASKS_NOTIFY="0", OBUNTU_AI_TASKS_STATE=f"{_TMP}/fake-state.json", STUB_DIR=str(STUBS),
                  GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1")
for k in ("CLAUDE_CONFIG_DIR", "CODEX_HOME", "GEMINI_CLI_HOME"):
    os.environ.pop(k, None)
pathlib.Path(f"{_TMP}/run").mkdir()
HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1]))  # .../lib/obuntu

from ai import usage as au  # noqa: E402
from ai.tasks import cli as at  # noqa: E402
from ai.tasks import route as rt  # noqa: E402
from ai.tasks import store  # noqa: E402


def _no_network(*a, **k):
    raise AssertionError("tests must never call a provider")


au._http_json = _no_network

# One stub for every CLI. Behaviour per CLI (and per Claude account) from $STUB_DIR/<name>.mode:
#   ok | limit | stderr-limit | sleep | fail. Every call is logged to <name>.calls.
# The claude stub keeps "sessions" per config dir, like the real CLI: --session-id creates
# one, --resume fails with "No conversation found" when it isn't in that config dir.
STUB = r'''#!/usr/bin/env python3
import json, os, pathlib, sys, time
name = pathlib.Path(sys.argv[0]).name
d = pathlib.Path(os.environ["STUB_DIR"])
acct = pathlib.Path(os.environ["CLAUDE_CONFIG_DIR"]).name if os.environ.get("CLAUDE_CONFIG_DIR") else "default"
mf = d / f"{name}.{acct}.mode"
if not mf.exists():
    mf = d / f"{name}.mode"
mode = mf.read_text().strip() if mf.exists() else "ok"
prompt = sys.stdin.read() if ("-" in sys.argv or name == "claude") else (sys.argv[sys.argv.index("-p") + 1] if "-p" in sys.argv else "")
with open(d / f"{name}.calls", "a") as f:
    f.write(json.dumps({"argv": sys.argv[1:], "cwd": os.getcwd(), "prompt": prompt, "pid": os.getpid(),
                        "account": acct}) + "\n")
if name == "claude":
    sess = d / "sessions" / acct
    sess.mkdir(parents=True, exist_ok=True)
    if "--resume" in sys.argv:
        sid = sys.argv[sys.argv.index("--resume") + 1]
        if not (sess / sid).exists():
            print(f"No conversation found with session ID: {sid}", file=sys.stderr)
            sys.exit(1)
    if "--session-id" in sys.argv:
        (sess / sys.argv[sys.argv.index("--session-id") + 1]).write_text("x")
    print(json.dumps({"type": "system", "subtype": "init", "model": "stub-model", "session_id": "s1"}), flush=True)
    print(json.dumps({"type": "assistant", "message": {"content": [{"type": "text", "text": "working on it sk-ant-abcdefghijklmnopqrstuvwxyz0123"},
          {"type": "tool_use", "name": "Edit", "input": {"file_path": "app.py"}}]}}), flush=True)
    if mode == "limit":
        print(json.dumps({"type": "result", "subtype": "success", "is_error": True,
                          "result": "Claude AI usage limit reached|%d" % (int(time.time()) + 3600)}), flush=True)
        sys.exit(1)
    if mode == "sleep":
        time.sleep(60)
    if "--permission-mode" in sys.argv and sys.argv[sys.argv.index("--permission-mode") + 1] == "acceptEdits":
        with open("app.py", "a") as f:
            f.write("# fixed by claude\n")
    print(json.dumps({"type": "result", "subtype": "success", "is_error": False, "result": "Fixed app.py",
                      "usage": {"input_tokens": 1200, "output_tokens": 300}}), flush=True)
    sys.exit(0)
print(f"{name}: step 1", flush=True)
if mode == "limit":
    print("ERROR: You've hit your usage limit. Try again in 2h 5m.", file=sys.stderr, flush=True)
    sys.exit(1)
if mode == "stderr-limit":
    for _ in range(100):      # keeps retrying like Gemini CLI does on 429
        print("Attempt failed with status 429. Retrying... RESOURCE_EXHAUSTED", file=sys.stderr, flush=True)
        time.sleep(0.2)
    sys.exit(0)
if mode == "sleep":
    time.sleep(60)
if mode == "fail":
    print("some unrelated crash", file=sys.stderr, flush=True)
    sys.exit(3)
print(f"{name}: all done", flush=True)
'''
for _n in ("claude", "codex", "gemini", "agy"):
    _p = STUBS / _n
    _p.write_text(STUB)
    _p.chmod(0o755)


def prov(pid, kind="subscription", ready=True, model="auto"):
    return {"id": pid, "kind": kind, "ready": ready, "signed_in": ready, "installed": True, "configured": ready,
            "policy_allowed": True, "policy_reason": "", "supports_vision": False, "model": model, "models": []}


def use(pid, rem, plan=None):
    return {"id": pid, "remaining_pct": rem, "exact": True, "unlimited": False, "windows": [], "plan": plan,
            "available": True, "installed": True, "signed_in": True, "obuntu": {}}


def set_state(usage=None, providers=None, mode="hybrid", routes=None):
    st = {"providers": providers or [prov("claude-sub", model="sonnet"), prov("codex-sub"), prov("gemini-sub"),
                                     prov("antigravity-sub", ready=False)],
          "policy": {"mode": mode}, "routes": routes or {},
          "usage": {"providers": usage if usage is not None else [use("claude-sub", 80), use("codex-sub", 70),
                                                                  use("gemini-sub", 90)]}}
    pathlib.Path(os.environ["OBUNTU_AI_TASKS_STATE"]).write_text(json.dumps(st))


def set_mode(name, mode, account=None):
    (STUBS / (f"{name}.{account}.mode" if account else f"{name}.mode")).write_text(mode)


def calls(name):
    p = STUBS / f"{name}.calls"
    return [json.loads(x) for x in p.read_text().splitlines()] if p.exists() else []


def set_config(text):
    p = pathlib.Path(f"{_TMP}/config/obuntu/ai-usage.toml")
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(text)


def kinds(t, kind):
    return [e for e in t.get("events", []) if e["kind"] == kind]


def run_bg(tid):
    th = threading.Thread(target=lambda: at.Supervisor(tid, in_process=True).run(), daemon=True)
    th.start()
    return th


def wait_for(fn, timeout=15.0):
    end = time.time() + timeout
    while time.time() < end:
        v = fn()
        if v:
            return v
        time.sleep(0.05)
    raise AssertionError("timed out waiting")


def git(*args, cwd):
    return subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", *args], cwd=cwd, check=True,
                          capture_output=True, text=True).stdout


class Base(unittest.TestCase):
    def setUp(self):
        import shutil
        shutil.rmtree(store.TASKS_DIR, ignore_errors=True)
        shutil.rmtree(STUBS / "sessions", ignore_errors=True)
        pathlib.Path(f"{_TMP}/config/obuntu/ai-accounts.toml").unlink(missing_ok=True)
        shutil.rmtree(f"{_TMP}/data/obuntu/ai-accounts", ignore_errors=True)
        for f in (au.LIMITS_FILE, au.USAGE_LOG):
            f.unlink(missing_ok=True)
        for f in list(STUBS.glob("*.mode")) + list(STUBS.glob("*.calls")):
            f.unlink()
        set_config("")
        set_state()
        self.wd = pathlib.Path(tempfile.mkdtemp(dir=_TMP))
        (self.wd / "app.py").write_text("print('hi')\n")

    def new(self, prompt="fix the failing test in app.py", **kw):
        kw.setdefault("project", str(self.wd))
        kw.setdefault("workspace", "direct")
        return at.new(prompt, spawn=False, **kw)

    def run_fg(self, t):
        at.Supervisor(t["id"], in_process=True).run()
        return store.load(t["id"])

    def decide(self, t, **kw):
        return rt.decide(t["job"], 0, rt.gather(t["id"]), pinned=t.get("pinned"), **kw)


class Routing(Base):
    def test_job_guess(self):
        self.assertEqual(rt.guess_job("fix the bug in parser.py"), "coding")
        self.assertEqual(rt.guess_job("review the architecture and plan a migration"), "deep")
        self.assertEqual(rt.guess_job("summarize this README"), "fast")

    def test_auto_prefers_strong_provider_with_quota(self):
        self.assertIn(self.decide(self.new())["pick"], ("claude-sub", "codex-sub"))

    def test_below_reserve_skipped(self):
        set_state(usage=[use("claude-sub", 5), use("codex-sub", 70), use("gemini-sub", 90)])
        r = self.decide(self.new())
        self.assertNotEqual(r["pick"], "claude-sub")
        self.assertFalse(next(c for c in r["candidates"] if c["key"] == "claude-sub")["ok"])

    def test_chosen_provider_may_use_the_reserve(self):
        set_state(usage=[use("claude-sub", 5), use("codex-sub", 70), use("gemini-sub", 90)])
        t = self.new(provider="claude-sub", pin=True)
        self.assertEqual(self.decide(t)["pick"], "claude-sub")
        self.assertEqual(self.decide(t, force="claude-sub")["pick"], "claude-sub")

    def test_rate_limited_skipped(self):
        au.mark_limited("claude-sub", until=time.time() + 600)
        au.mark_limited("codex-sub", until=time.time() + 600)
        r = self.decide(self.new())
        self.assertEqual(r["pick"], "gemini-sub")
        self.assertIn("skipped", r["why"])

    def test_not_signed_in_and_non_harness_ignored(self):
        set_state(providers=[prov("anthropic", kind="cloud"), prov("codex-sub"), prov("antigravity-sub", ready=False)])
        self.assertEqual(self.decide(self.new())["pick"], "codex-sub")

    def test_local_policy_without_local_fails_cleanly(self):
        t = self.new()
        set_state(mode="local")
        t = self.run_fg(t)
        self.assertEqual(t["status"], "failed")
        self.assertIn("No AI can take this thread", t["reason"])
        self.assertTrue(t["needs_user"])
        self.assertTrue(kinds(t, "needs_user"))

    def test_provider_choice_runs_there(self):
        t = self.run_fg(self.new(provider="gemini-sub"))
        self.assertEqual((t["status"], t["provider"]), ("done", "gemini-sub"))
        c = calls("gemini")[0]
        self.assertEqual(c["cwd"], str(self.wd))
        self.assertEqual(c["argv"][c["argv"].index("--approval-mode") + 1], "auto_edit")

    def test_plan_mode_is_read_only(self):
        self.run_fg(self.new(provider="codex-sub", mode="plan"))
        argv = calls("codex")[0]["argv"]
        self.assertEqual(argv[argv.index("--sandbox") + 1], "read-only")


class Accounts(Base):
    """Two Claude accounts on different plans (a Pro and a Max)."""

    def setUp(self):
        super().setUp()
        from ai import accounts as aa
        aa.add_account("claude", "Pro")
        aa.add_account("claude", "Max")
        self.keys = {a["label"]: a["usage_id"] for a in aa.list_accounts("claude")}
        # the stub CLI names an account by its config dir
        self.dirs = {a["id"].split("@")[-1]: pathlib.Path(a["dir"]).name for a in aa.list_accounts("claude") if a["dir"]}
        # the default account is out of quota; Pro and Max have plenty
        set_state(usage=[use("claude-sub", 3, "pro"), use(self.keys["Pro"], 90, "pro"),
                         use(self.keys["Max"], 60, "max5"), use("codex-sub", 95), use("gemini-sub", 95)])

    def test_heavy_work_goes_to_the_bigger_plan(self):
        r = self.decide(self.new("refactor the parser module"), force="claude-sub")
        self.assertEqual(r["pick"], self.keys["Max"])        # 5 x 60 % left beats 1 x 90 %

    def test_light_work_stays_on_the_smaller_plan(self):
        r = self.decide(self.new("summarize the changelog", job="fast"), force="claude-sub")
        self.assertEqual(r["pick"], self.keys["Pro"])

    def test_account_failover_before_provider(self):
        set_mode("claude", "limit", account=self.dirs["max"])
        t = self.run_fg(self.new("refactor the parser module", provider="claude-sub"))
        self.assertEqual(t["status"], "done", t["reason"])
        self.assertEqual(t["key"], self.keys["Pro"])         # Max -> Pro, still Claude
        self.assertEqual(calls("codex"), [])
        self.assertIn(self.keys["Max"], au.active_limits())   # limit recorded per account
        accts = [c["account"] for c in calls("claude")]
        self.assertEqual(accts, [self.dirs["max"], self.dirs["pro"]])               # ran with each account's config dir
        swap = kinds(t, "swap")[-1]
        self.assertEqual((swap["data"]["frm"], swap["data"]["to"], swap["data"]["how"]),
                         (self.keys["Max"], self.keys["Pro"], "replay"))
        self.assertIn("ORIGINAL REQUEST:\nrefactor the parser module", calls("claude")[-1]["prompt"])

    def test_pin_to_one_account(self):
        set_mode("claude", "limit", account=self.dirs["max"])
        t = self.run_fg(self.new("refactor the parser", provider="claude-sub", account="claude@max", pin=True))
        self.assertEqual(t["status"], "limited")
        self.assertEqual([c["account"] for c in calls("claude")], [self.dirs["max"]])

    def test_accounts_json_contract(self):
        rows = at.accounts_json()
        claude = [r for r in rows if r["provider"] == "claude-sub"]
        self.assertEqual(len(claude), 3)
        for r in rows:
            self.assertTrue({"id", "provider", "label", "signed_in"} <= set(r))


class Running(Base):
    def test_success_records_exact_tokens_and_files_private(self):
        t = self.run_fg(self.new(provider="claude-sub"))
        self.assertEqual(t["status"], "done")
        rows = [r for r in au.read_log() if r.get("src") == "ai-tasks"]
        self.assertEqual((rows[-1]["in"], rows[-1]["out"], rows[-1]["est"]), (1200, 300, False))
        d = store.task_dir(t["id"])
        self.assertEqual(stat.S_IMODE(d.stat().st_mode), 0o700)
        for f in ("task.json", "output.log"):
            self.assertEqual(stat.S_IMODE((d / f).stat().st_mode), 0o600, f)
        self.assertIn("→ Edit app.py", (d / "output.log").read_text())
        self.assertNotIn("sk-ant-abcdefghijklmnop", (d / "output.log").read_text() + (d / "task.json").read_text())
        self.assertEqual(kinds(t, "tool")[0]["text"], "Edit app.py")
        self.assertEqual(kinds(t, "assistant")[-1]["text"], "Fixed app.py")

    def test_default_folder_created(self):
        t = at.new("write a hello world script", spawn=False)
        self.assertTrue(pathlib.Path(t["project"]).is_dir())
        self.assertEqual(t["workspace_mode"], "direct")

    def test_home_refused(self):
        with self.assertRaises(at.Error):
            at.new("x", project=_TMP, spawn=False, workspace="sandbox")

    def test_plain_failure_does_not_hand_off(self):
        set_mode("codex", "fail")
        t = self.run_fg(self.new(provider="codex-sub"))
        self.assertEqual(t["status"], "failed")
        self.assertIn("code 3", t["reason"])
        self.assertEqual(calls("claude"), [])
        self.assertTrue(kinds(t, "error"))

    def test_spawned_helper_end_to_end(self):
        t = at.new("fix the failing test", project=str(self.wd), provider="codex-sub", workspace="direct")
        t = wait_for(lambda: (lambda x: x if x["status"] in ("done", "failed") else None)(store.load(t["id"])))
        self.assertEqual(t["status"], "done", t.get("reason"))
        self.assertNotEqual(t["supervisor_pid"], os.getpid())


class Handoff(Base):
    def test_rate_limit_hands_off_with_context(self):
        set_mode("claude", "limit")
        t = self.run_fg(self.new(provider="claude-sub"))
        self.assertEqual(t["status"], "done", t["reason"])
        self.assertNotEqual(t["provider"], "claude-sub")
        self.assertEqual(t["handoffs"], 1)
        self.assertIn("claude-sub", au.active_limits())            # recorded in ai.usage
        self.assertEqual([r for r in au.read_log() if not r["ok"]][-1]["err"], "rate_limit")
        nxt = calls({"codex-sub": "codex", "gemini-sub": "gemini"}[t["provider"]])[0]
        self.assertEqual(nxt["cwd"], str(self.wd))                  # same folder
        self.assertIn("ORIGINAL REQUEST:\nfix the failing test", nxt["prompt"])
        self.assertIn("→ Edit app.py", nxt["prompt"])                # activity carried over
        self.assertIn("Claude Code hit a limit", nxt["prompt"])
        self.assertTrue((store.task_dir(t["id"]) / "handoff-1.md").is_file())
        self.assertEqual(kinds(t, "swap")[-1]["data"]["how"], "replay")

    def test_stderr_limit_while_running_hands_off(self):
        set_mode("gemini", "stderr-limit")
        start = time.time()
        t = self.run_fg(self.new(provider="gemini-sub"))
        self.assertLess(time.time() - start, 10)                    # killed, not left retrying
        self.assertEqual(t["status"], "done")
        self.assertNotEqual(t["provider"], "gemini-sub")
        self.assertIn("gemini-sub", au.active_limits())

    def test_reserve_crossed_mid_run_hands_off(self):
        set_config("[tasks]\nwatch_interval = 0.3\n")
        set_mode("codex", "sleep")
        t = self.new(provider="codex-sub")
        th = run_bg(t["id"])
        wait_for(lambda: calls("codex"))
        set_state(usage=[use("claude-sub", 80), use("codex-sub", 4), use("gemini-sub", 90)])
        th.join(15)
        t = store.load(t["id"])
        self.assertEqual(t["status"], "done")
        self.assertNotEqual(t["provider"], "codex-sub")

    def test_max_handoffs(self):
        set_config("[tasks]\nmax_handoffs = 1\n")
        for n in ("claude", "codex", "gemini"):
            set_mode(n, "limit")
        t = self.run_fg(self.new())
        self.assertEqual(t["status"], "failed")
        self.assertIn("gave up", t["reason"])

    def test_user_switch_mid_run(self):
        set_mode("codex", "sleep")
        t = self.new(provider="codex-sub")
        th = run_bg(t["id"])
        wait_for(lambda: calls("codex"))
        at.switch(t["id"], "gemini-sub")
        th.join(15)
        t = store.load(t["id"])
        self.assertEqual((t["status"], t["provider"]), ("done", "gemini-sub"))
        self.assertIn("you switched it to Gemini CLI", calls("gemini")[0]["prompt"])


class ContextSwap(Base):
    def test_follow_up_same_account_resumes_natively(self):
        t = self.run_fg(self.new(provider="claude-sub"))
        at.send(t["id"], "also add a test", spawn=False)
        t = self.run_fg(t)
        self.assertEqual(t["status"], "done")
        first, second = calls("claude")
        sid = first["argv"][first["argv"].index("--session-id") + 1]
        self.assertEqual(second["argv"][second["argv"].index("--resume") + 1], sid)
        self.assertEqual(second["prompt"], "also add a test")       # only what's new
        self.assertEqual([e["text"] for e in kinds(t, "user")], ["fix the failing test in app.py", "also add a test"])

    def test_model_swap_keeps_session(self):
        t = self.run_fg(self.new(provider="claude-sub"))
        at.switch(t["id"], model="opus", spawn=False)
        at.send(t["id"], "now tidy up", spawn=False)
        t = self.run_fg(t)
        last = calls("claude")[-1]["argv"]
        self.assertIn("--resume", last)
        self.assertEqual(last[last.index("--model") + 1], "opus")
        swap = kinds(t, "swap")[-1]
        self.assertEqual(swap["data"]["how"], "native")
        self.assertIn("Context swapped", swap["text"])

    def test_provider_swap_replays_history(self):
        t = self.run_fg(self.new(provider="claude-sub"))
        at.switch(t["id"], "codex-sub", spawn=False)
        at.send(t["id"], "and update the docs", spawn=False)
        t = self.run_fg(t)
        p = calls("codex")[-1]["prompt"]
        self.assertIn("USER:\nfix the failing test in app.py", p)
        self.assertIn("ASSISTANT (Claude Code):\nFixed app.py", p)
        self.assertIn("NEW MESSAGE FROM THE USER:\nand update the docs", p)
        self.assertEqual(kinds(t, "swap")[-1]["data"]["how"], "replay")

    def test_missing_session_falls_back_to_replay(self):
        t = self.run_fg(self.new(provider="claude-sub"))
        import shutil
        shutil.rmtree(STUBS / "sessions")                           # e.g. the CLI's history was cleared
        at.send(t["id"], "continue please", spawn=False)
        t = self.run_fg(t)
        self.assertEqual(t["status"], "done", t["reason"])
        last = calls("claude")[-1]
        self.assertNotIn("--resume", last["argv"])
        self.assertIn("NEW MESSAGE FROM THE USER:\ncontinue please", last["prompt"])


class Pin(Base):
    def test_pinned_thread_never_switches(self):
        set_mode("claude", "limit")
        t = self.run_fg(self.new(provider="claude-sub", pin=True))
        self.assertEqual(t["status"], "limited")
        self.assertIn("Pinned", t["reason"])
        self.assertEqual(calls("codex") + calls("gemini"), [])

    def test_pin_to_limited_provider_does_not_run_elsewhere(self):
        au.mark_limited("codex-sub", until=time.time() + 600)
        t = self.run_fg(self.new(provider="codex-sub", pin=True))
        self.assertEqual(t["status"], "limited")
        self.assertEqual(calls("claude") + calls("codex"), [])

    def test_pin_and_unpin(self):
        t = self.new()
        at.pin(t["id"], "gemini-sub")
        self.assertEqual(store.load(t["id"])["pinned"], "gemini-sub")
        at.pin(t["id"], unpin=True)
        self.assertIsNone(store.load(t["id"])["pinned"])
        with self.assertRaises(at.Error):
            at.pin(t["id"], "anthropic")


class Concurrency(Base):
    def test_per_provider_limit_routes_second_thread_elsewhere(self):
        set_config("[tasks.per_provider]\nclaude-sub = 1\n")
        set_mode("claude", "sleep")
        a = self.new(provider="claude-sub")
        th = run_bg(a["id"])
        wait_for(lambda: store.load(a["id"])["status"] == "running")
        r = self.decide(self.new())
        self.assertNotEqual(r["pick"], "claude-sub")
        self.assertIn("already runs 1 thread", next(c["why"] for c in r["candidates"] if c["key"] == "claude-sub"))
        at.stop(a["id"])
        th.join(10)

    def test_low_window_allows_one(self):
        set_state(usage=[use("claude-sub", 20), use("codex-sub", 70), use("gemini-sub", 90)])
        snap = rt.usage_snapshot()
        self.assertEqual(rt.slot_limit("claude-sub", snap, rt.cfg()), 1)
        self.assertEqual(rt.slot_limit("codex-sub", snap, rt.cfg()), 2)

    def test_global_max_queues_then_runs(self):
        set_config("[tasks]\nmax_parallel = 1\n")
        set_mode("claude", "sleep")
        a = self.new(provider="claude-sub")
        tha = run_bg(a["id"])
        wait_for(lambda: store.load(a["id"])["status"] == "running")
        b = self.new(provider="codex-sub")
        thb = run_bg(b["id"])
        wait_for(lambda: store.load(b["id"])["status"] == "queued" and "waiting" in store.load(b["id"])["reason"])
        self.assertEqual(calls("codex"), [])
        at.stop(a["id"])
        tha.join(10)
        thb.join(15)
        self.assertEqual(store.load(b["id"])["status"], "done")


class Stop(Base):
    def test_stop_kills_cli(self):
        set_mode("codex", "sleep")
        t = self.new(provider="codex-sub")
        th = run_bg(t["id"])
        wait_for(lambda: calls("codex"))
        child = calls("codex")[0]["pid"]
        at.stop(t["id"])
        th.join(10)
        self.assertFalse(th.is_alive())
        self.assertEqual(store.load(t["id"])["status"], "stopped")
        alive = store.pid_alive(child)
        if alive:
            alive = "codex" in pathlib.Path(f"/proc/{child}/cmdline").read_text(errors="replace")
        self.assertFalse(alive)

    def test_stop_spawned_helper(self):
        set_mode("claude", "sleep")
        t = at.new("long job", project=str(self.wd), provider="claude-sub", workspace="direct")
        wait_for(lambda: calls("claude"))
        t = at.stop(t["id"])
        self.assertEqual(t["status"], "stopped")
        wait_for(lambda: not store.pid_alive(t["supervisor_pid"], t["id"]), timeout=5)

    def test_dead_helper_reaped(self):
        t = self.new()
        t.update(status="running", supervisor_pid=999999)
        store.save(t)
        self.assertEqual(at.public(store.load(t["id"]))["status"], "failed")


class Sandbox(Base):
    def make_repo(self):
        git("init", "-q", cwd=self.wd)
        git("add", "-A", cwd=self.wd)
        git("commit", "-q", "-m", "init", cwd=self.wd)
        (self.wd / "notes.txt").write_text("my untracked notes\n")

    def test_worktree_sandbox_then_apply(self):
        self.make_repo()
        t = self.run_fg(self.new(provider="claude-sub", workspace="sandbox"))
        self.assertEqual(t["status"], "done", t["reason"])
        self.assertEqual(t["workspace"]["kind"], "worktree")
        self.assertNotEqual(calls("claude")[0]["cwd"], str(self.wd))
        self.assertTrue((pathlib.Path(t["cwd"]) / "notes.txt").is_file())       # untracked files came along
        self.assertNotIn("fixed by claude", (self.wd / "app.py").read_text())    # your folder untouched
        self.assertTrue(t["needs_user"])
        d = at.diff(t["id"])
        self.assertEqual([(f["path"], f["status"]) for f in d["files"]], [("app.py", "modified")])
        self.assertIn("+# fixed by claude", d["files"][0]["patch"])
        at.apply(t["id"])
        self.assertIn("fixed by claude", (self.wd / "app.py").read_text())
        self.assertEqual(at.diff(t["id"])["files"], [])                         # new baseline
        at.delete(t["id"])
        self.assertNotIn(str(store.task_dir(t["id"])), git("worktree", "list", cwd=self.wd))

    def test_copy_sandbox_discard(self):
        t = self.run_fg(self.new(provider="claude-sub", workspace="sandbox"))
        self.assertEqual(t["workspace"]["kind"], "copy")
        self.assertEqual(len(at.diff(t["id"])["files"]), 1)
        at.discard(t["id"])
        self.assertEqual(at.diff(t["id"])["files"], [])
        self.assertEqual((self.wd / "app.py").read_text(), "print('hi')\n")

    def test_apply_refuses_conflicts(self):
        self.make_repo()
        t = self.run_fg(self.new(provider="claude-sub", workspace="sandbox"))
        (self.wd / "app.py").write_text("print('changed by me')\n")
        with self.assertRaises(at.Error):
            at.apply(t["id"])
        self.assertEqual((self.wd / "app.py").read_text(), "print('changed by me')\n")


class Contract(Base):
    def cli(self, *args, stdin=None):
        r = subprocess.run([sys.executable, str(HERE / "cli.py"), *args], capture_output=True, text=True,
                           input=stdin, timeout=60)
        return r.returncode, json.loads(r.stdout) if r.stdout.strip() else None

    def test_cli_round_trip(self):
        code, out = self.cli("new", "--project", str(self.wd), "--prompt", "-", "--provider", "codex-sub",
                             "--direct", "--json", stdin="fix it from stdin")
        self.assertEqual(code, 0)
        tid = out["id"]
        wait_for(lambda: store.load(tid)["status"] == "done")
        code, ls = self.cli("list", "--json")
        row = next(x for x in ls if x["id"] == tid)
        for k in ("id", "title", "project", "provider", "account", "model", "status", "updated_at", "sandbox",
                  "needs_user"):
            self.assertIn(k, row)
        code, sh = self.cli("show", tid, "--json")
        self.assertEqual(sh["events"][0]["kind"], "user")
        self.assertEqual(sh["events"][0]["text"], "fix it from stdin")
        for e in sh["events"]:
            self.assertTrue({"seq", "ts", "kind", "text", "data"} <= set(e))
            self.assertIn(e["kind"], store.EVENT_KINDS)
        self.assertEqual(self.cli("pin", tid, "--provider", "gemini-sub")[1], {"ok": True})
        self.assertEqual(self.cli("pin", tid, "--unpin")[1], {"ok": True})
        self.assertEqual(self.cli("diff", tid, "--json")[1]["files"], [])
        code, err = self.cli("show", "nope", "--json")
        self.assertEqual(code, 1)
        self.assertIn("error", err)
        self.assertEqual(self.cli("delete", tid)[1], {"ok": True})

    def test_watch_streams_new_events(self):
        t = self.new()
        buf = io.StringIO()
        at.watch(out=buf, once=True)                 # baseline: nothing old is replayed
        self.assertEqual(buf.getvalue(), "")
        time.sleep(0.02)
        at.send(t["id"], "hello", spawn=False)
        at.watch(out=buf, once=True)
        # a fresh watch() call has a fresh baseline, so drive one watcher over time instead
        lines = []

        class W(io.StringIO):
            def write(self, s):
                lines.append(s)
                return len(s)
        w = W()
        th = threading.Thread(target=lambda: at.watch(out=w, interval=0.05), daemon=True)
        th.start()
        time.sleep(0.2)
        at.pin(t["id"], "codex-sub")
        wait_for(lambda: any('"pinned to Codex"' in x for x in lines), timeout=5)
        ev = json.loads(next(x for x in lines if "pinned to Codex" in x))
        self.assertEqual(ev["thread_id"], t["id"])


if __name__ == "__main__":
    unittest.main(verbosity=1)
