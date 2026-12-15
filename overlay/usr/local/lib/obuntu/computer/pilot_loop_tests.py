#!/usr/bin/env python3
"""Offline tests for the Pilot native loop (computer.pilot_loop).

Run:  python3 /usr/local/lib/obuntu/computer/pilot_loop_tests.py
Fake HUD, fake actuator, synthetic screen state, recorded provider replies. No network, no
screen capture, no input injection, no Hyprland calls.
"""
from __future__ import annotations

import atexit
import json
import os
import pathlib
import shutil
import sys
import tempfile
import threading
import time
import unittest

_TMP = tempfile.mkdtemp(prefix="obuntu-pilot-loop-tests-")
atexit.register(shutil.rmtree, _TMP, True)
os.environ.update(HOME=_TMP, XDG_STATE_HOME=f"{_TMP}/state", XDG_CACHE_HOME=f"{_TMP}/cache",
                  XDG_CONFIG_HOME=f"{_TMP}/config", XDG_RUNTIME_DIR=f"{_TMP}/run")
os.environ.pop("HYPRLAND_INSTANCE_SIGNATURE", None)
os.environ.pop("WAYLAND_DISPLAY", None)
pathlib.Path(f"{_TMP}/run").mkdir(parents=True)
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from computer import PAUSE_FLAG_PATH, Rect, ScreenState, UIElement  # noqa: E402
from computer import pilot_loop as PL  # noqa: E402
from computer import providers as P  # noqa: E402
from computer.safety import HumanOverrideMonitor  # noqa: E402


def policy(mode="hybrid", shots=True):
    return {"ai": {"mode": mode, "allow_cloud_providers": True, "allow_subscriptions": True,
                   "approved_cloud_providers": [], "redact_pii": False},
            "computer": {"allow_cloud_screenshots": shots}}


def state(win_class="firefox"):
    els = [
        UIElement(id="e1", role="entry", name="Search", rect=Rect(100, 100, 300, 30), editable=True),
        UIElement(id="b2", role="push button", name="Send", rect=Rect(500, 100, 80, 30)),
    ]
    return ScreenState(
        timestamp=time.time(),
        monitors=[{"name": "eDP-1", "x": 0, "y": 0, "w": 1920, "h": 1080, "scale": 1.0, "focused": True}],
        windows=[{"address": "0x1", "class": win_class, "title": "Mail", "pid": 1, "workspace": "1",
                  "x": 0, "y": 0, "w": 1920, "h": 1080, "focused": True}],
        active_window={"address": "0x1", "class": win_class, "title": "Mail", "pid": 1, "workspace": "1",
                       "x": 0, "y": 0, "w": 1920, "h": 1080},
        cursor=(5, 5), elements=els, tiers_used=["hyprland", "atspi"])


class FakeHud:
    def __init__(self, decisions=()):
        self.extra = {}
        self.updates = []
        self.confirms = []
        self.decisions = list(decisions)

    def update(self, **kw):
        self.updates.append(kw)

    def hide_for_capture(self, hide):
        pass

    def flash_and_clear(self, status, caption, hold_s=0):
        self.updates.append({"status": status, "caption": caption})

    def request_confirmation(self, summary, reason, target_rect=None, timeout_s=40):
        self.confirms.append((summary, reason))
        return self.decisions.pop(0) if self.decisions else "deny"


class FakeActuator:
    def __init__(self):
        self.calls = []

    def __getattr__(self, name):
        def f(*a, **kw):
            self.calls.append((name, a, kw))
            return True, f"{name} ok"
        return f


class Recorder:
    def __init__(self, *responses, on_call=None):
        self.responses = list(responses)
        self.calls = []
        self.on_call = on_call

    def __call__(self, url, payload, headers, timeout):
        self.calls.append(json.loads(json.dumps(payload)))
        if self.on_call:
            self.on_call(len(self.calls))
        return self.responses.pop(0)


def keys(_pid):
    return "test-key"


def tool(id_, name, inp):
    return {"type": "tool_use", "id": id_, "name": name, "toolset_name": "computer", "input": inp}


END = {"content": [{"type": "text", "text": "All done."}], "stop_reason": "end_turn"}


def run(be, hud=None, monitor=None, act=None, st=None, confirm=True, **kw):
    hud = hud or FakeHud()
    monitor = monitor or HumanOverrideMonitor(enable_mouse_takeover=False, pause_on_takeover=True)
    act = act or FakeActuator()
    st = st or state()
    res = PL.run_native_task("send the mail", be, "", hud=hud, monitor=monitor, actuator=act,
                             policy=kw.pop("pol", policy()), steps_limit=kw.pop("steps", 6), confirm_enabled=confirm,
                             observe_override=lambda **_k: st, sleep=lambda s: time.sleep(min(s, 0.01)), **kw)
    return res, hud, act


class NativeLoopTests(unittest.TestCase):
    def setUp(self):
        PAUSE_FLAG_PATH.unlink(missing_ok=True)
        (PL.RUNTIME_DIR / "abort").unlink(missing_ok=True)

    def test_actions_run_and_task_is_recorded(self):
        rec = Recorder({"content": [tool("t1", "left_click", {"coordinate": [250, 115]}),
                                    tool("t2", "type", {"text": "hello"})], "stop_reason": "tool_use"}, END)
        be = P.AnthropicComputerUse(transport=rec, key_lookup=keys)
        res, hud, act = run(be)
        self.assertEqual(res["status"], "done", res)
        self.assertEqual([c[0] for c in act.calls], ["click", "type_text"])
        self.assertEqual(act.calls[0][1][:2], (250, 115))
        results = rec.calls[1]["messages"][2]["content"]
        self.assertTrue(all(not r.get("is_error") for r in results))
        task = PL.load_tasks()[0]
        self.assertEqual((task["id"], task["status"]), (res["task_id"], "done"))
        steps = (PL.TASKS_DIR / task["id"] / "steps.jsonl").read_text().splitlines()
        self.assertEqual(len(steps), 2)
        self.assertEqual(hud.extra, {})

    def test_send_button_needs_approval_and_decline_is_reported(self):
        rec = Recorder({"content": [tool("t1", "left_click", {"coordinate": [540, 115]})], "stop_reason": "tool_use"}, END)
        be = P.AnthropicComputerUse(transport=rec, key_lookup=keys)
        res, hud, act = run(be, hud=FakeHud(decisions=["deny"]))
        self.assertEqual(len(hud.confirms), 1)
        self.assertIn("Send", hud.confirms[0][0])
        self.assertEqual(act.calls, [])
        self.assertTrue(rec.calls[1]["messages"][2]["content"][0]["is_error"])

    def test_provider_safety_check_always_asks_and_is_acknowledged(self):
        r1 = {"id": "r1", "output": [{"type": "computer_call", "call_id": "c1",
                                      "pending_safety_checks": [{"id": "sc", "code": "x", "message": "Odd page"}],
                                      "actions": [{"type": "click", "button": "left", "x": 10, "y": 10}]}]}
        r2 = {"id": "r2", "output": [{"type": "message", "content": [{"type": "output_text", "text": "ok"}]}]}
        rec = Recorder(r1, r2)
        be = P.OpenAIComputerUse(transport=rec, key_lookup=keys)
        res, hud, act = run(be, hud=FakeHud(decisions=["approve"]), confirm=False)
        self.assertEqual(len(hud.confirms), 1)
        self.assertEqual(rec.calls[1]["input"][0]["acknowledged_safety_checks"][0]["id"], "sc")
        self.assertEqual(res["status"], "done")

    def test_stop_at_card_aborts(self):
        rec = Recorder({"content": [tool("t1", "left_click", {"coordinate": [540, 115]})], "stop_reason": "tool_use"})
        be = P.AnthropicComputerUse(transport=rec, key_lookup=keys)
        res, _hud, act = run(be, hud=FakeHud(decisions=["abort"]))
        self.assertEqual(res["status"], "aborted")
        self.assertEqual(act.calls, [])

    def test_takeover_pauses_then_hand_back_resumes(self):
        def on_call(n):
            if n == 1:  # user grabs the mouse while the model is thinking; hands back shortly after
                PAUSE_FLAG_PATH.write_text(json.dumps({"reason": "takeover"}))
                threading.Timer(0.15, lambda: PAUSE_FLAG_PATH.unlink(missing_ok=True)).start()
        rec = Recorder({"content": [tool("t1", "left_click", {"coordinate": [5, 5]})], "stop_reason": "tool_use"},
                       END, on_call=on_call)
        be = P.AnthropicComputerUse(transport=rec, key_lookup=keys)
        res, hud, act = run(be)
        self.assertEqual(act.calls, [])  # the late action was dropped
        self.assertEqual(res["status"], "done")
        res_block = rec.calls[1]["messages"][2]["content"][0]
        self.assertTrue(res_block["is_error"] and "took over" in res_block["content"])
        self.assertTrue(any("took over" in h for h in res["history"]))
        self.assertTrue(any(u.get("status") == "paused" for u in hud.updates))

    def test_terminal_command_is_gated_for_text_planner(self):
        replies = iter(['{"action":"type","element_id":"e1","text":"rm -rf ~/build","submit":true,"say":"Cleaning"}',
                        '{"action":"done","text":"Cleaned","say":"Done"}'])
        be = P.TextOnlyPlanner(complete=lambda m, s, sc: (next(replies), "ollama:qwen3"))
        res, hud, act = run(be, st=state("foot"), pol=policy(mode="local", shots=False), hud=FakeHud(decisions=["approve"]))
        self.assertEqual(len(hud.confirms), 1)
        self.assertEqual(act.calls[0][0], "type_into_element")
        self.assertEqual(res["status"], "done")

    def test_question_waits_for_reply(self):
        replies = iter(['{"action":"ask_user","text":"Which account?","say":"Need input"}',
                        '{"action":"done","text":"Used work","say":"Done"}'])
        seen = []

        def complete(m, s, sc):
            seen.append(m[0]["content"])
            return next(replies), "ollama:qwen3"
        threading.Timer(0.1, lambda: PL.reply("the work one")).start()
        be = P.TextOnlyPlanner(complete=complete)
        res, _hud, _act = run(be, pol=policy(mode="local", shots=False))
        self.assertEqual(res["status"], "done")
        self.assertIn("the work one", seen[1])

    def test_background_needs_foreground(self):
        replies = iter(['{"action":"key","text":"Ctrl+S","say":"Saving"}'])
        be = P.TextOnlyPlanner(complete=lambda m, s, sc: (next(replies), "ollama:qwen3"))
        monitor = HumanOverrideMonitor(enable_mouse_takeover=False, pause_on_takeover=True)
        threading.Timer(0.2, lambda: monitor.trigger_abort("test stop")).start()
        res, hud, act = run(be, monitor=monitor, pol=policy(mode="local", shots=False), background=True)
        self.assertEqual(act.calls, [])
        self.assertTrue(any("foreground" in str(u.get("caption", "")).lower() for u in hud.updates))
        self.assertEqual(res["status"], "aborted")
        PAUSE_FLAG_PATH.unlink(missing_ok=True)

    def test_background_refuses_screenshot_backends(self):
        be = P.AnthropicComputerUse(transport=Recorder(), key_lookup=keys)
        res, _h, _a = run(be, background=True)
        self.assertEqual(res["status"], "error")

    def test_three_bad_replies_stop(self):
        be = P.TextOnlyPlanner(complete=lambda m, s, sc: ("no idea", "ollama:qwen3"))
        res, _h, _a = run(be, pol=policy(mode="local", shots=False))
        self.assertEqual(res["status"], "error")


class ResolveTests(unittest.TestCase):
    def test_auto_without_route_uses_semantic_loop(self):
        self.assertEqual(PL.resolve_backend(None, None, None, policy())[0], None)

    def test_explicit_cloud_without_screenshots_degrades_to_text(self):
        be, note = PL.resolve_backend("anthropic-cu", "anthropic", None, policy(shots=False))
        self.assertIsInstance(be, P.TextOnlyPlanner)
        self.assertEqual(be.route, "anthropic")
        self.assertIn("screenshot", note.lower())

    def test_explicit_cloud_in_local_mode_is_refused(self):
        with self.assertRaises(P.ProviderUnavailable):
            PL.resolve_backend("gemini-cu", None, None, policy(mode="local"))

    def test_auto_text_route_uses_semantic_loop(self):
        self.assertIsNone(PL.resolve_backend("auto", "ollama", "qwen3:8b", policy(mode="local"))[0])

    def test_privacy_labels(self):
        self.assertEqual(PL.privacy_label(P.TextOnlyPlanner()), "on this computer")
        self.assertEqual(PL.privacy_label(P.TextOnlyPlanner(route_provider="anthropic")), "text to cloud")
        self.assertEqual(PL.privacy_label(P.LocalVisionPilot()), "on this computer")
        self.assertEqual(PL.privacy_label(P.GeminiComputerUse()), "screenshots to cloud")


if __name__ == "__main__":
    unittest.main(verbosity=1)
