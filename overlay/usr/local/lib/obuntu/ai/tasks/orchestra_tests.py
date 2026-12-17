#!/usr/bin/env python3
"""Offline tests for Obuntu AI thread orchestration (ai.tasks.orchestra): sub-threads and
hand-back, waiting/resume, queue and steer, cancel, groups, settle, model size ("cheapest
capable first"), token counts, and the Grok / OpenAI providers.

Run:  python3 -m unittest -q ai.tasks.orchestra_tests   (from lib/obuntu)
Stand-in CLIs only (the stubs from tasks_tests plus a slow `grok`); never a real AI.
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import contextlib
import io
import json
import os
import pathlib
import subprocess
import sys
import threading
import time
import unittest

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parents[1]))
from ai.tasks import tasks_tests as tt  # noqa: E402  (sets up the throwaway HOME, PATH and stub CLIs)
from ai.tasks import cli as at  # noqa: E402
from ai.tasks import orchestra  # noqa: E402
from ai.tasks import route as rt  # noqa: E402
from ai.tasks import runner  # noqa: E402
from ai.tasks import store  # noqa: E402

os.environ["OBUNTU_AI_TASKS_NO_SPAWN"] = "1"      # hand-backs never start real helper processes here

# A stand-in `grok`: reads the prompt from stdin, logs the call, "slow" mode takes 1.5 s.
GROK = r'''#!/usr/bin/env python3
import json, os, pathlib, sys, time
d = pathlib.Path(os.environ["STUB_DIR"])
mf = d / "grok.mode"
mode = mf.read_text().strip() if mf.exists() else "ok"
prompt = sys.stdin.read()
with open(d / "grok.calls", "a") as f:
    f.write(json.dumps({"argv": sys.argv[1:], "cwd": os.getcwd(), "prompt": prompt,
                        "env": {k: bool(os.environ.get(k)) for k in ("XAI_API_KEY", "CODEX_API_KEY")}}) + "\n")
if mode == "slow":
    time.sleep(1.5)
if mode == "sleep":
    time.sleep(60)
print("grok did: " + prompt.splitlines()[0][:60])
'''
(tt.STUBS / "grok").write_text(GROK)
(tt.STUBS / "grok").chmod(0o755)


def providers_all():
    return [tt.prov("claude-sub", model="sonnet"), tt.prov("codex-sub"), tt.prov("gemini-sub"), tt.prov("grok-sub")]


def usage_all():
    return [tt.use(p, 80) for p in ("claude-sub", "codex-sub", "gemini-sub", "grok-sub")]


class Base(tt.Base):
    def setUp(self):
        super().setUp()
        tt.set_state(providers=providers_all(), usage=usage_all())

    def finish_in_process(self, tid):
        at.Supervisor(tid, in_process=True).run()
        return store.load(tid)


class Tiers(Base):
    def test_pick_tier(self):
        self.assertEqual(rt.pick_tier("fast", 100, "summarize this"), "local")
        self.assertEqual(rt.pick_tier("coding", 800, "fix the typo in app.py"), "small")
        self.assertEqual(rt.pick_tier("coding", 5000, "implement the parser"), "medium")
        self.assertEqual(rt.pick_tier("coding", 800, "review the architecture and plan the migration"), "large")
        self.assertEqual(rt.next_tier("small"), "medium")
        self.assertEqual(rt.next_tier("large"), "large")

    def test_small_tier_uses_a_small_model_and_large_a_big_one(self):
        t = self.new()
        r = rt.decide("coding", 0, rt.gather(t["id"]), tier="small")
        self.assertEqual((r["provider"], r["model"]), ("claude-sub", "haiku"))
        r = rt.decide("coding", 0, rt.gather(t["id"]), tier="large")
        self.assertEqual(r["model"], {"claude-sub": "opus", "gemini-sub": "gemini-2.5-pro"}.get(r["provider"]))

    def test_cheapest_first_local_then_plans_then_api(self):
        local = {"id": "ollama", "kind": "local", "ready": True, "signed_in": True, "installed": True,
                 "configured": True, "policy_allowed": True, "policy_reason": "", "supports_vision": False,
                 "model": "auto", "models": ["qwen2.5-coder:7b"]}
        api = tt.prov("openai", kind="cloud")
        tt.set_state(providers=providers_all() + [local, api], usage=usage_all())
        inp = rt.gather("")
        self.assertEqual(rt.decide("fast", 100, inp, tier="local")["provider"], "ollama")
        order = [c["provider"] for c in rt.decide("coding", 0, inp, tier="small")["candidates"]]
        self.assertEqual(order[-1], "openai")                   # pay-per-use keys come last
        self.assertNotEqual(order[0], "openai")
        self.assertEqual(rt.decide("coding", 0, inp, tier="large")["candidates"][-1]["provider"], "ollama")

    def test_config_overrides_model_per_size(self):
        tt.set_config('[tasks.tiers.claude-sub]\nsmall = "claude-haiku-9"\n')
        r = rt.decide("coding", 0, rt.gather(""), tier="small")
        self.assertEqual(r["model"], "claude-haiku-9")

    def test_named_model_wins_over_size(self):
        t = self.new(provider="claude-sub", model="opus")
        r = rt.decide("coding", 0, rt.gather(t["id"]), tier="small", force="claude-sub", model_pref=t["model_pref"])
        self.assertEqual(r["model"], "opus")

    def test_escalate_goes_one_size_up_and_reruns(self):
        tt.set_mode("gemini", "fail")
        t = self.new(tier="small", provider="gemini-sub")
        t = self.run_fg(t)
        self.assertEqual(t["status"], "failed")
        orchestra.escalate(t["id"], spawn=False)
        t = store.load(t["id"])
        self.assertEqual((t["tier"], t["status"]), ("medium", "queued"))
        t = self.run_fg(t)
        self.assertEqual(t["status"], "done")
        argv = tt.calls("claude")[-1]["argv"]
        self.assertEqual(argv[argv.index("--model") + 1], "sonnet")


class SubThreads(Base):
    def parent(self, **kw):
        return self.new("plan the work", tier="off", **kw)

    def test_delegate_links_child_and_starts_cheap(self):
        p = self.parent(group="Release")
        c = orchestra.delegate(p["id"], "fix the typo in app.py", spawn=False)
        self.assertEqual((c["parent"], c["tier"], c["group"], c["project"]), (p["id"], "auto", "Release", p["project"]))
        pub = at.public(store.load(c["id"]))
        self.assertEqual(pub["parent"], p["id"])
        self.assertIn(c["id"], at.public(store.load(p["id"]))["children"])
        self.assertIn("short report", store.load(c["id"])["prompt"])

    def test_naming_a_provider_turns_the_size_off(self):
        p = self.parent()
        c = orchestra.delegate(p["id"], "do it", provider="gemini-sub", spawn=False)
        self.assertEqual(c["tier"], "off")

    def test_limits(self):
        tt.set_config("[tasks]\nmax_children = 2\nmax_depth = 2\n")
        p = self.parent()
        a = orchestra.delegate(p["id"], "one", spawn=False)
        orchestra.delegate(p["id"], "two", spawn=False)
        with self.assertRaisesRegex(orchestra.Error, "at most"):
            orchestra.delegate(p["id"], "three", spawn=False)
        b = orchestra.delegate(a["id"], "grandchild", spawn=False)
        with self.assertRaisesRegex(orchestra.Error, "levels deep"):
            orchestra.delegate(b["id"], "too deep", spawn=False)

    def test_result_goes_back_and_parent_waits_then_resumes(self):
        p = self.run_fg(self.parent())                              # parent finishes its own turn first
        self.assertEqual(p["status"], "done")
        c = orchestra.delegate(p["id"], "fix the typo in app.py", spawn=False)
        orchestra.on_finish(p["id"])                                # (helper hook after the parent's turn)
        self.assertEqual(store.load(p["id"])["status"], "waiting")
        self.assertEqual(at.public(store.load(p["id"]))["state"], "waiting")
        c = self.run_fg(store.load(c["id"]))                        # the child runs and ends
        self.assertEqual(c["status"], "done")
        p = store.load(p["id"])
        ev = [e for e in p["events"] if e["kind"] == "child"]
        self.assertEqual(len(ev), 1)
        self.assertIn("finished", ev[0]["text"])
        self.assertIn("Fixed app.py", ev[0]["text"])
        self.assertEqual((ev[0]["data"]["child"], p["status"]), (c["id"], "queued"))   # parent resumes by itself
        p = self.run_fg(p)                                          # ...and sees the result
        self.assertEqual(p["status"], "done")
        prompt = tt.calls("claude")[-1]["prompt"]
        self.assertIn("Fixed app.py", prompt)
        self.assertFalse(any(e["data"].get("pending") for e in p["events"]))

    def test_delegating_from_an_idle_parent_makes_it_wait(self):
        p = self.run_fg(self.parent())
        self.assertEqual(p["status"], "done")
        orchestra.delegate(p["id"], "side job", spawn=False)
        p = store.load(p["id"])
        self.assertEqual((p["status"], at.public(p)["state"]), ("waiting", "waiting"))
        self.assertIn("sub-thread", p["reason"])

    def test_a_report_that_arrives_as_the_parent_ends_is_kept(self):
        t = self.new("job", provider="grok-sub")
        store.inbox_push(t["id"], {"kind": "child", "text": "late report", "data": {"child": "c9", "pending": True}})
        t = self.run_fg(t)                        # the inbox is read when the run ends
        self.assertEqual(len([e for e in store.load(t["id"])["events"] if e["kind"] == "child"]), 1)

    def test_parent_resumes_only_after_the_last_child(self):
        p = self.run_fg(self.parent())
        a = orchestra.delegate(p["id"], "first", spawn=False)
        b = orchestra.delegate(p["id"], "second", spawn=False)
        orchestra.on_finish(p["id"])
        self.run_fg(store.load(a["id"]))
        self.assertEqual(store.load(p["id"])["status"], "waiting")
        self.run_fg(store.load(b["id"]))
        p = store.load(p["id"])
        self.assertEqual(p["status"], "queued")
        self.assertEqual(len([e for e in p["events"] if e["kind"] == "child"]), 2)

    def test_failed_child_is_reported_not_hidden(self):
        tt.set_mode("claude", "fail")
        tt.set_mode("codex", "fail")
        tt.set_mode("gemini", "fail")
        p = self.run_fg(self.parent())
        c = orchestra.delegate(p["id"], "break", provider="gemini-sub", spawn=False)
        orchestra.on_finish(p["id"])
        c = self.run_fg(store.load(c["id"]))
        self.assertEqual(c["status"], "failed")
        e = [x for x in store.load(p["id"])["events"] if x["kind"] == "child"][0]
        self.assertEqual(e["data"]["child_status"], "failed")
        self.assertIn("failed", e["text"])

    def test_child_result_reaches_a_running_parent_through_its_inbox(self):
        tt.set_mode("grok", "slow")
        p = self.new("long job", provider="grok-sub")
        th = tt.run_bg(p["id"])
        tt.wait_for(lambda: tt.calls("grok"))
        orchestra.handback({"id": "c1", "parent": p["id"], "status": "done", "title": "helper", "events": [
            {"kind": "assistant", "text": "all good", "data": {}}], "tokens": {"in": 1, "out": 2}})
        th.join(20)
        tt.wait_for(lambda: len(tt.calls("grok")) >= 2)             # it carried on with the result
        p = store.load(p["id"])
        self.assertIn("all good", tt.calls("grok")[1]["prompt"])
        self.assertEqual(len([e for e in p["events"] if e["kind"] == "child"]), 1)


class QueueSteerCancel(Base):
    def test_queue_sends_after_the_run_ends(self):
        tt.set_mode("grok", "slow")
        t = self.new("first job", provider="grok-sub")
        th = tt.run_bg(t["id"])
        tt.wait_for(lambda: tt.calls("grok"))
        r = orchestra.queue(t["id"], "and then also write the notes")
        self.assertTrue(r["queued"])
        th.join(30)
        tt.wait_for(lambda: len(tt.calls("grok")) == 2)
        t = tt.wait_for(lambda: (x := store.load(t["id"])) and x["status"] == "done" and x)
        self.assertIn("write the notes", tt.calls("grok")[1]["prompt"])
        users = [e for e in t["events"] if e["kind"] == "user"]
        self.assertEqual([u["data"].get("queued") for u in users], [None, True])

    def test_steer_interrupts_and_continues(self):
        tt.set_mode("grok", "sleep")
        t = self.new("long job", provider="grok-sub")
        th = tt.run_bg(t["id"])
        tt.wait_for(lambda: tt.calls("grok"))
        tt.set_mode("grok", "ok")
        orchestra.steer(t["id"], "stop that, do this instead")
        th.join(30)
        t = store.load(t["id"])
        self.assertEqual(t["status"], "done")
        self.assertEqual(len(tt.calls("grok")), 2)
        self.assertIn("do this instead", tt.calls("grok")[1]["prompt"])
        self.assertTrue(any(a.get("kind") == "steer" for a in t["attempts"]))

    def test_queue_on_an_idle_thread_sends_it_now(self):
        t = self.run_fg(self.new("first"))
        r = at.orchestra.queue(t["id"], "second")
        self.assertFalse(r["queued"])
        self.assertEqual(store.load(t["id"])["status"], "queued")

    def test_cancel_stops_the_whole_tree(self):
        tt.set_mode("grok", "sleep")
        p = self.run_fg(self.new("parent"))
        c = orchestra.delegate(p["id"], "child work", provider="grok-sub", spawn=False)
        orchestra.on_finish(p["id"])
        th = tt.run_bg(c["id"])
        tt.wait_for(lambda: tt.calls("grok"))
        out = orchestra.cancel(p["id"])
        th.join(30)
        self.assertEqual(set(out["cancelled"]), {p["id"], c["id"]})
        for tid in (p["id"], c["id"]):
            x = store.load(tid)
            self.assertEqual((x["status"], x["cancelled"]), ("stopped", True))
        self.assertTrue(at.public(store.load(c["id"]))["cancelled"])
        with self.assertRaisesRegex(orchestra.Error, "cancelled"):
            orchestra.delegate(p["id"], "more", spawn=False)


class GroupsAndSettle(Base):
    def test_groups_and_archive(self):
        a = self.run_fg(self.new("one", group="Release"))
        b = self.run_fg(self.new("two"))
        orchestra.set_group(b["id"], "Release")
        g = orchestra.groups()
        self.assertEqual([(x["name"], len(x["threads"]), x["done"]) for x in g], [("Release", 2, 2)])
        orchestra.archive(a["id"])
        self.assertEqual({x["id"] for x in at.list_threads()}, {b["id"]})
        self.assertEqual({x["id"] for x in at.list_threads(include_archived=True)}, {a["id"], b["id"]})
        orchestra.archive(a["id"], on=False)
        self.assertEqual(len(at.list_threads()), 2)
        orchestra.set_group(b["id"], "")
        self.assertEqual(orchestra.groups()[0]["threads"], [a["id"]])

    def test_group_is_inherited_and_sets_on_children(self):
        p = self.run_fg(self.new("parent"))
        c = orchestra.delegate(p["id"], "child", spawn=False)
        orchestra.set_group(p["id"], "Work")
        self.assertEqual(store.load(c["id"])["group"], "Work")

    def test_settle_refuses_unapplied_changes_then_frees_the_sandbox(self):
        t = self.run_fg(self.new("fix it", workspace="sandbox", provider="claude-sub"))
        self.assertTrue(t["needs_user"])                             # the stub edited app.py in the sandbox
        with self.assertRaisesRegex(orchestra.Error, "apply or discard"):
            orchestra.settle(t["id"])
        at.discard(t["id"])
        path = store.load(t["id"])["workspace"]["path"]
        out = orchestra.settle(t["id"])
        self.assertEqual(out["sandboxes_freed"], 1)
        self.assertFalse(os.path.exists(path))
        x = store.load(t["id"])
        self.assertTrue(x["archived"])
        self.assertEqual(at.list_threads(), [])

    def test_cannot_settle_while_children_work(self):
        p = self.run_fg(self.new("parent"))
        orchestra.delegate(p["id"], "child", spawn=False)           # queued = active
        with self.assertRaisesRegex(orchestra.Error, "stop"):
            orchestra.settle(p["id"])

    def test_delete_removes_sub_threads(self):
        p = self.run_fg(self.new("parent"))
        c = orchestra.delegate(p["id"], "child", spawn=False)
        at.delete(p["id"])
        self.assertIsNone(store.load(c["id"]))


class TokensAndContract(Base):
    def test_tokens_per_thread_and_total(self):
        p = self.run_fg(self.new("plan"))
        c = orchestra.delegate(p["id"], "child", spawn=False)
        c = self.run_fg(store.load(c["id"]))
        self.assertEqual(c["tokens"]["in"], 1200)
        self.assertEqual(c["tokens"]["out"], 300)
        pub = at.public(store.load(p["id"]))
        self.assertEqual(pub["tokens"]["in"], 1200)
        self.assertEqual(pub["tokens_total"]["in"], 2400)
        self.assertEqual(pub["tokens_total"]["out"], 600)

    def test_estimated_flag_for_clis_without_counts(self):
        t = self.run_fg(self.new("hi", provider="gemini-sub"))
        self.assertTrue(t["tokens"]["estimated"])
        self.assertGreater(t["tokens"]["in"], 0)

    def test_public_fields(self):
        t = self.new("x")
        pub = at.public(t)
        for k in ("state", "parent", "children", "group", "archived", "tier", "tokens", "tokens_total", "queued",
                  "imported", "cancelled"):
            self.assertIn(k, pub)
        self.assertEqual(pub["state"], "waiting")                    # queued, nothing running yet

    def test_states(self):
        self.assertEqual([store.state_of({"status": s}) for s in
                          ("running", "queued", "waiting", "done", "failed", "stopped", "limited", "handing_off")],
                         ["running", "waiting", "waiting", "done", "failed", "waiting", "waiting", "running"])

    def cli(self, *argv):
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = at.main(list(argv))
        return rc, json.loads(buf.getvalue() or "null")

    def test_cli_commands(self):
        p = self.run_fg(self.new("parent"))
        rc, out = self.cli("delegate", p["id"], "--prompt", "small job", "--tier", "small", "--json")
        self.assertEqual((rc, out["parent"], out["tier"]), (0, p["id"], "small"))
        rc, out = self.cli("group", p["id"], "Alpha")
        self.assertEqual((rc, out["group"]), (0, "Alpha"))
        rc, out = self.cli("groups", "--json")
        self.assertEqual(out[0]["name"], "Alpha")
        rc, out = self.cli("cancel", p["id"])
        self.assertEqual(rc, 0)
        rc, out = self.cli("settle", p["id"], "--force")
        self.assertEqual(rc, 0)
        rc, out = self.cli("list", "--json")
        self.assertEqual(out, [])
        rc, out = self.cli("list", "--json", "--all")
        self.assertEqual(len(out), 2)
        rc, out = self.cli("delegate", "nope", "--prompt", "x")
        self.assertEqual(rc, 1)
        self.assertIn("error", out)


class GrokAndOpenAI(Base):
    def test_grok_command(self):
        spec = runner.build_cmd("grok-sub", "grok-4", "edit", "do it", "/work")
        self.assertEqual(spec["argv"][:5], ["grok", "--cwd", "/work", "-p", "--permission-mode"])
        self.assertIn("acceptEdits", spec["argv"])
        self.assertEqual(spec["argv"][spec["argv"].index("-m") + 1], "grok-4")
        self.assertEqual(spec["stdin"], "do it")
        self.assertIn("plan", runner.build_cmd("grok-sub", None, "plan", "x", "/w")["argv"])

    def test_openai_runs_through_codex_with_the_api_key(self):
        spec = runner.build_cmd("openai", "gpt-x", "edit", "do it", "/work")
        self.assertEqual(spec["argv"][:2], ["codex", "exec"])
        self.assertEqual(spec["stdin"], "do it")
        self.assertEqual(rt.HARNESS["openai"]["bin"], "codex")
        from ai import providers as ap
        old = ap.get_api_key
        ap.get_api_key = lambda pid: "sk-test-123456789012345678" if pid == "openai" else ""
        try:
            self.assertEqual(runner.provider_env("openai")["CODEX_API_KEY"], "sk-test-123456789012345678")
            self.assertEqual(runner.provider_env("codex-sub"), {})
        finally:
            ap.get_api_key = old

    def test_grok_key_only_when_not_signed_in(self):
        from ai import providers as ap
        old = ap.get_api_key
        ap.get_api_key = lambda pid: "xai-test-1234567890123456" if pid == "xai" else ""
        os.environ.pop("XAI_API_KEY", None)
        home = pathlib.Path(os.environ["HOME"]) / ".grok"
        try:
            self.assertEqual(runner.provider_env("grok-sub"), {"XAI_API_KEY": "xai-test-1234567890123456"})
            home.mkdir(exist_ok=True)
            (home / "auth.json").write_text("{}")
            self.assertEqual(runner.provider_env("grok-sub"), {})
        finally:
            ap.get_api_key = old
            (home / "auth.json").unlink(missing_ok=True)

    def test_grok_thread_runs_and_counts_tokens(self):
        t = self.run_fg(self.new("explain app.py", provider="grok-sub", model="grok-4"))
        self.assertEqual((t["status"], t["provider"], t["model"]), ("done", "grok-sub", "grok-4"))
        c = tt.calls("grok")[0]
        self.assertEqual(c["cwd"], str(self.wd))
        self.assertIn("explain app.py", c["prompt"])
        self.assertEqual(at.public(t)["provider_label"], "Grok")
        self.assertGreater(t["tokens"]["in"], 0)

    def test_grok_and_openai_are_threads_providers(self):
        keys = {p["id"] for p in at.providers()}
        self.assertIn("grok-sub", keys)
        self.assertIn("openai", keys)
        self.assertEqual(rt.make_key("openai", None), "openai")

    def test_usage_row_for_grok(self):
        from ai import usage as au
        self.assertIn("grok-sub", au.OTHER_CLIS)
        self.assertEqual(au._grok_usage_parse("Plan usage: 37% used, resets in 2h"), 37.0)
        self.assertEqual(au._grok_usage_parse('{"usage": {"remaining_percent": 80}}'), 20.0)
        self.assertIsNone(au._grok_usage_parse("signed in as someone"))


if __name__ == "__main__":
    unittest.main()
