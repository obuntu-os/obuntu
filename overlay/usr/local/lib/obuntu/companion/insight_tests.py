#!/usr/bin/env python3
"""The phone's security screen, fixes and Ask AI, over the real signed HTTPS server with a stand-in phone.
Nothing real is scanned, fixed or sent to an AI: the report, the fix and the AI are stand-ins.

    cd overlay/usr/local/lib/obuntu && python3 -m unittest -q companion.insight_tests
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import unittest
from typing import Any

from ai import explain
from companion import insight
from companion.native_app_tests import _LiveEnv, _SseStreamClient

FIX = {"changes": ["Blocks incoming connections you have not allowed."], "commands": ["ufw --force enable"]}


def report() -> dict[str, Any]:
    f = {"id": "CE-04", "title": "Firewall", "why": "w", "text": "Off since alice@example.com changed it", "detail": "10.2.3.4",
         "state": "action", "fix": FIX, "manual": ""}
    ok = {"id": "CE-06", "title": "Secure Boot", "why": "w", "text": "", "detail": "", "state": "ok", "fix": None, "manual": ""}
    return {"headline": "1 thing needs you", "subline": "", "state": "action", "actions": 1, "reboot": {"required": False},
            "background": {"next_run_text": "04:09"}, "checked": 5,
            "areas": [{"id": "firewall", "title": "Firewall & network", "icon": "x", "state": "action", "summary": "1 to look at", "findings": [f, ok]}]}


class Phone(unittest.TestCase):
    def setUp(self):
        self.env = _LiveEnv(self)
        self.ran: list[list[str]] = []
        self.sent: list[str] = []
        self.jobs: list[Any] = []
        self.collected = 0
        self.ai_breaks = False

        def collect():
            self.collected += 1
            return report()

        class Ex:
            build_pack = staticmethod(lambda kind, ident="", **kw: explain.build_pack(kind, ident, runner=lambda a: "", names=[], **kw))
            preview = staticmethod(lambda p: {**explain.preview(p, {}), "route": {"ok": True, "local": False, "note": "Leaves this computer: sent to X."}})

        def ask(pack, text):
            self.sent.append(text)
            if self.ai_breaks:
                raise RuntimeError("secret detail")
            return {"ok": True, "response": "Turn it on."}
        app = self.env.app
        app.insight = insight.Insight(collect=collect, explain=Ex, notes=app.desk.notifications, wake=app.events.wake,
                                      spawn=lambda argv: self.ran.append(argv) or 0, ask=ask, thread=self.jobs.append)

    def run_jobs(self):
        while self.jobs:
            self.jobs.pop(0)()

    def test_let_ai_fix_it(self):
        ph = self.env.pair_phone()
        calls: list[list[str]] = []
        self.env.app.asks.allow = lambda *a: True
        ins = self.env.app.insight
        ins._fix_cli = lambda a: (calls.append(a), {"error": "Another fix is running."} if a[0] == "undo" else {"id": "b" * 12, "stage": "planning", "error": ""})[1]
        ins._ask = lambda pack, text: {"ok": True, "response": "Turn it on.", "fix": "c" * 12}
        ask = ph.call("POST", "/api/ask", {"alert": 1})[1]["ask"]
        go = lambda **kw: ph.call("POST", "/api/ask/fix", kw)                              # noqa: E731
        self.assertEqual(go(op="start", id=ask)[0], 404)                                   # not answered yet
        ph.call("POST", "/api/ask", {"ask": ask})
        self.jobs.pop()()
        self.assertTrue(ph.call("GET", "/api/ask")[1]["answers"][0]["can_fix"])
        self.assertEqual(go(op="start", id=ask)[1]["fix"]["stage"], "planning")
        self.assertEqual(go(op="start", id=ask)[0], 404)                                   # once
        go(op="approve", id="b" * 12, hash="d" * 32)
        self.assertEqual(calls, [["start", "c" * 12], ["approve", "b" * 12, "d" * 32]])
        for bad in (dict(op="work", id="b" * 12), dict(op="approve", id="b" * 12, hash="x"), dict(op="show", id="../x"), dict(op="answer", id="b" * 12, answer="maybe")):
            self.assertEqual(go(**bad)[0], 400, bad)
        self.assertEqual(go(op="undo", id="b" * 12), (409, {"error": "Another fix is running."}))
        other = self.env.pair_phone(name="Other", allow_polkit=False)
        self.assertEqual(other.call("POST", "/api/ask/fix", {"op": "show", "id": "b" * 12})[0], 403)
        self.assertEqual(len(calls), 3)

    def test_report_is_plain_redacted_and_reused(self):
        ph = self.env.pair_phone(allow_polkit=False)
        st, r = ph.call("GET", "/api/security")
        self.assertEqual((st, r["headline"], r["areas"][0]["findings"][0]["fix"]), (200, "1 thing needs you", FIX))
        self.assertNotIn("alice@example.com", str(r))
        self.assertNotIn("10.2.3.4", str(r))
        self.assertFalse(r["can_fix"])
        ph.call("GET", "/api/security")
        self.assertEqual(self.collected, 1, "opening the screen twice reuses the report")

    def test_unpaired_or_unsigned_gets_nothing(self):
        ph = self.env.pair_phone()
        for path in ("/api/security", "/api/ask"):
            self.assertEqual(ph.raw("GET", path)[0], 401)
        self.assertEqual(self.collected, 0)

    def test_a_fix_needs_the_prompt_switch_and_a_real_fixable_finding(self):
        ph = self.env.pair_phone(allow_polkit=False)
        self.assertEqual(ph.call("POST", "/api/security/fix", {"id": "CE-04"})[0], 403)
        self.env.devices.set_polkit(True, ph.device)
        for bad in ("CE-06", "nope", "CE-04; reboot", ""):
            self.assertEqual(ph.call("POST", "/api/security/fix", {"id": bad})[0], 404, bad)
        self.assertEqual(self.jobs, [])
        self.assertEqual(ph.call("POST", "/api/security/fix", {"id": "CE-04"})[0], 200)
        self.assertEqual(ph.call("GET", "/api/security")[1]["fixing"], {"id": "CE-04", "state": "running"})
        self.assertEqual(ph.call("POST", "/api/security/fix", {"id": "CE-04"})[0], 409, "one at a time")
        self.run_jobs()
        self.assertEqual(self.ran, [["obuntu-security", "fix-all", "--only", "CE-04"]])
        self.assertEqual(ph.call("GET", "/api/security")[1]["fixing"]["state"], "done")
        self.assertEqual(self.collected, 2, "checked again after the fix")

    def test_ask_ai_previews_first_and_sends_only_when_told(self):
        ph = self.env.pair_phone()
        st, p = ph.call("POST", "/api/ask", {"alert": 1})
        self.assertEqual(st, 200)
        self.assertEqual((p["local"], p["ready"]), (False, True))
        self.assertIn("Leaves this computer", p["note"])
        self.assertNotIn("alice@example.com", p["text"])
        self.run_jobs()
        self.assertEqual(self.sent, [], "a preview sends nothing")
        self.assertEqual(ph.call("GET", "/api/ask")[1]["answers"], [])
        self.assertEqual(ph.call("POST", "/api/ask", {"ask": p["ask"]})[0], 200)
        self.assertEqual(ph.call("GET", "/api/ask")[1]["answers"][0]["state"], "thinking")
        self.run_jobs()
        self.assertEqual(self.sent, [p["text"]], "exactly the text that was shown")
        a = ph.call("GET", "/api/ask")[1]["answers"][0]
        self.assertEqual((a["state"], a["text"]), ("done", "Turn it on."))
        self.assertEqual(ph.call("POST", "/api/ask", {"ask": p["ask"]})[0], 404, "a question is sent once")

    def test_ask_ai_only_about_what_this_phone_can_see(self):
        ph = self.env.pair_phone()
        self.env.rows.append({"id": 7, "app": "Chat", "summary": "private", "body": "hello", "urgency": 1})
        self.assertEqual(ph.call("POST", "/api/ask", {"alert": 7})[0], 404)
        self.assertEqual(ph.call("POST", "/api/ask", {"check": "nope"})[0], 404)
        self.assertEqual(ph.call("POST", "/api/ask", {})[0], 404)
        self.assertEqual(ph.call("POST", "/api/ask", {"check": "CE-04"})[0], 200)

    def test_answers_belong_to_the_phone_that_asked(self):
        a, b = self.env.pair_phone(), self.env.pair_phone()
        ask = a.call("POST", "/api/ask", {"alert": 1})[1]["ask"]
        self.assertEqual(b.call("POST", "/api/ask", {"ask": ask})[0], 404)
        self.assertEqual(a.call("POST", "/api/ask", {"ask": ask})[0], 200)
        self.run_jobs()
        self.assertEqual(b.call("GET", "/api/ask")[1]["answers"], [])

    def test_ai_failure_is_an_answer_too(self):
        ph = self.env.pair_phone()
        ask = ph.call("POST", "/api/ask", {"alert": 1})[1]["ask"]
        self.ai_breaks = True
        ph.call("POST", "/api/ask", {"ask": ask})
        self.run_jobs()
        a = ph.call("GET", "/api/ask")[1]["answers"][0]
        self.assertEqual(a["state"], "failed")
        self.assertNotIn("secret detail", a["text"])

    def test_the_answer_is_pushed_live(self):
        ph = self.env.pair_phone()
        stream = _SseStreamClient(ph)
        self.addCleanup(stream.close)
        self.assertEqual(stream.read_event(timeout=2.0)[0], "hello")
        ask = ph.call("POST", "/api/ask", {"alert": 1})[1]["ask"]
        ph.call("POST", "/api/ask", {"ask": ask})
        self.run_jobs()
        for _ in range(8):
            ev, data, _ = stream.read_event(timeout=2.0)
            if ev == "insight" and data["answers"][0]["state"] == "done":
                return
        self.fail("no live answer")

    def test_started_fix_id_is_returned_with_answer(self):
        ph = self.env.pair_phone(allow_polkit=True)
        ask = ph.call("POST", "/api/ask", {"alert": 1})[1]["ask"]
        self.env.app.insight._ask = lambda pack, text: {"ok": True, "response": "Fix it.", "fix": "aaaabbbbcccc"}
        self.env.app.insight._fix_cli = lambda argv: {"id": "112233445566", "stage": "planning"}
        ph.call("POST", "/api/ask", {"ask": ask})
        self.run_jobs()
        a0 = ph.call("GET", "/api/ask")[1]["answers"][0]
        self.assertTrue(a0["can_fix"])
        self.assertEqual(a0["fix_id"], "")
        rc, body = ph.call("POST", "/api/ask/fix", {"op": "start", "id": ask})
        self.assertEqual((rc, body["fix"]["id"]), (200, "112233445566"))
        a1 = ph.call("GET", "/api/ask")[1]["answers"][0]
        self.assertFalse(a1["can_fix"])
        self.assertEqual(a1["fix_id"], "112233445566")


if __name__ == "__main__":
    unittest.main()
