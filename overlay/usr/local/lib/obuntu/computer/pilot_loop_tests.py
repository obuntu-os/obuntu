#!/usr/bin/env python3
"""Offline tests for the Pilot native loop (computer.pilot_loop).

Run:  python3 /usr/local/lib/obuntu/computer/pilot_loop_tests.py
Fake HUD, fake actuator, synthetic screen state, recorded provider replies. No network, no
screen capture, no input injection, no Hyprland calls.
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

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
import unittest.mock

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
        self.assertEqual([c[0] for c in act.calls], ["click_element", "type_text"])
        self.assertEqual(act.calls[0][1][:2], (250, 115))
        results = rec.calls[1]["messages"][2]["content"]
        self.assertTrue(all(not r.get("is_error") for r in results))
        task = PL.load_tasks()[0]
        self.assertEqual((task["id"], task["status"]), (res["task_id"], "done"))
        steps = (PL.TASKS_DIR / task["id"] / "steps.jsonl").read_text().splitlines()
        self.assertEqual(len(steps), 2)
        self.assertEqual(hud.extra, {})

    def test_batched_click_then_type_on_multi_field_web_page_skips_stale_focus_check(self):
        from computer import Rect, ScreenState, UIElement
        els = [
            UIElement(id="d1", role="document web", name="Form", rect=Rect(0, 0, 1200, 800), focused=True, source="atspi"),
            UIElement(id="e1", role="entry", name="First name", rect=Rect(100, 100, 200, 30), editable=True, clickable=True, source="atspi"),
            UIElement(id="e2", role="entry", name="Last name", rect=Rect(100, 160, 200, 30), editable=True, clickable=True, source="atspi"),
        ]
        st = ScreenState(timestamp=0.0, monitors=[{"x": 0, "y": 0, "w": 1920, "h": 1080, "focused": True}],
                         windows=[{"address": "0x1", "class": "brave-browser", "title": "Form", "workspace": "1",
                                   "x": 0, "y": 0, "w": 1200, "h": 800}],
                         active_window={"address": "0x1", "class": "brave-browser", "title": "Form", "workspace": "1",
                                        "x": 0, "y": 0, "w": 1200, "h": 800},
                         cursor=(0, 0), elements=els, tiers_used=["atspi"])
        rec = Recorder({"content": [tool("t1", "left_click", {"coordinate": [150, 115]}),
                                    tool("t2", "type", {"text": "Alice"})], "stop_reason": "tool_use"}, END)
        be = P.AnthropicComputerUse(transport=rec, key_lookup=keys)
        res, _hud, act = run(be, st=st)
        self.assertEqual(res["status"], "done", res)
        self.assertEqual([c[0] for c in act.calls], ["click_element", "type_text"])

    def test_batched_escape_then_type_still_focuses_sole_field(self):
        from computer import Rect, ScreenState, UIElement
        els = [
            UIElement(id="d1", role="document web", name="Chat", rect=Rect(0, 0, 1200, 800), focused=True, source="atspi"),
            UIElement(id="e1", role="entry", name="Message", rect=Rect(100, 700, 400, 30), editable=True, clickable=True, source="atspi"),
        ]
        st = ScreenState(timestamp=0.0, monitors=[{"x": 0, "y": 0, "w": 1920, "h": 1080, "focused": True}],
                         windows=[{"address": "0x1", "class": "brave-browser", "title": "Chat", "workspace": "1",
                                   "x": 0, "y": 0, "w": 1200, "h": 800}],
                         active_window={"address": "0x1", "class": "brave-browser", "title": "Chat", "workspace": "1",
                                        "x": 0, "y": 0, "w": 1200, "h": 800},
                         cursor=(0, 0), elements=els, tiers_used=["atspi"])
        rec = Recorder({"content": [tool("t1", "key", {"text": "Escape"}),
                                    tool("t2", "type", {"text": "hello"})], "stop_reason": "tool_use"}, END)
        be = P.AnthropicComputerUse(transport=rec, key_lookup=keys)
        res, _hud, act = run(be, st=st)
        self.assertEqual(res["status"], "done", res)
        self.assertEqual([c[0] for c in act.calls], ["press_key", "click_element", "type_text"])

    def test_batched_ctrl_t_then_type_skips_stale_focus_check(self):
        from computer import Rect, ScreenState, UIElement
        els = [
            UIElement(id="d1", role="document web", name="Form", rect=Rect(0, 0, 1200, 800), focused=True, source="atspi"),
            UIElement(id="e1", role="entry", name="First", rect=Rect(100, 100, 200, 30), editable=True, clickable=True, source="atspi"),
            UIElement(id="e2", role="entry", name="Last", rect=Rect(100, 160, 200, 30), editable=True, clickable=True, source="atspi"),
        ]
        st = ScreenState(timestamp=0.0, monitors=[{"x": 0, "y": 0, "w": 1920, "h": 1080, "focused": True}],
                         windows=[{"address": "0x1", "class": "brave-browser", "title": "Form", "workspace": "1",
                                   "x": 0, "y": 0, "w": 1200, "h": 800}],
                         active_window={"address": "0x1", "class": "brave-browser", "title": "Form", "workspace": "1",
                                        "x": 0, "y": 0, "w": 1200, "h": 800},
                         cursor=(0, 0), elements=els, tiers_used=["atspi"])
        rec = Recorder({"content": [tool("t1", "key", {"text": "Ctrl+T"}),
                                    tool("t2", "type", {"text": "example.org"})], "stop_reason": "tool_use"}, END)
        be = P.AnthropicComputerUse(transport=rec, key_lookup=keys)
        res, _hud, act = run(be, st=st)
        self.assertEqual(res["status"], "done", res)
        self.assertEqual([c[0] for c in act.calls], ["press_key", "type_text"])

    def test_batched_ctrl_c_then_type_still_focuses_sole_field(self):
        from computer import Rect, ScreenState, UIElement
        els = [
            UIElement(id="d1", role="document web", name="Page", rect=Rect(0, 0, 1200, 800), focused=True, source="atspi"),
            UIElement(id="e1", role="entry", name="Search", rect=Rect(100, 100, 300, 30), editable=True, clickable=True, source="atspi"),
        ]
        st = ScreenState(timestamp=0.0, monitors=[{"x": 0, "y": 0, "w": 1920, "h": 1080, "focused": True}],
                         windows=[{"address": "0x1", "class": "brave-browser", "title": "Page", "workspace": "1",
                                   "x": 0, "y": 0, "w": 1200, "h": 800}],
                         active_window={"address": "0x1", "class": "brave-browser", "title": "Page", "workspace": "1",
                                        "x": 0, "y": 0, "w": 1200, "h": 800},
                         cursor=(0, 0), elements=els, tiers_used=["atspi"])
        rec = Recorder({"content": [tool("t1", "key", {"text": "Ctrl+C"}),
                                    tool("t2", "type", {"text": "query"})], "stop_reason": "tool_use"}, END)
        be = P.AnthropicComputerUse(transport=rec, key_lookup=keys)
        res, _hud, act = run(be, st=st)
        self.assertEqual(res["status"], "done", res)
        self.assertEqual([c[0] for c in act.calls], ["press_key", "click_element", "type_text"])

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

    def test_lock_screen_pauses_the_task_then_it_resumes_after_unlock(self):
        import lockstate
        lockstate.FAKE_PATH.parent.mkdir(parents=True, exist_ok=True)
        lockstate.FAKE_PATH.write_text("1\n")
        lockstate.forget()
        self.addCleanup(lambda: (lockstate.FAKE_PATH.unlink(missing_ok=True), lockstate.forget()))
        threading.Timer(0.3, lambda: (lockstate.FAKE_PATH.unlink(missing_ok=True), lockstate.forget())).start()
        rec = Recorder({"content": [tool("t1", "left_click", {"coordinate": [250, 115]})], "stop_reason": "tool_use"}, END)
        be = P.AnthropicComputerUse(transport=rec, key_lookup=keys)
        t0 = time.monotonic()
        res, hud, act = run(be)
        self.assertEqual(res["status"], "done", res)
        self.assertGreaterEqual(time.monotonic() - t0, 0.25, "it waited for the unlock")
        self.assertEqual([c[0] for c in act.calls], ["click_element"], "and then did the step")
        paused = [u for u in hud.updates if u.get("status") == "paused"]
        self.assertTrue(paused and paused[0]["caption"] == "Paused: screen locked", hud.updates)
        self.assertEqual(len(rec.calls), 2, "the model was not asked anything while locked")

    def test_screen_locking_while_the_model_thinks_drops_the_action(self):
        import lockstate

        def on_call(n):
            if n == 1:
                lockstate.FAKE_PATH.parent.mkdir(parents=True, exist_ok=True)
                lockstate.FAKE_PATH.write_text("1\n")
                lockstate.forget()
                threading.Timer(0.2, lambda: (lockstate.FAKE_PATH.unlink(missing_ok=True), lockstate.forget())).start()
        self.addCleanup(lambda: (lockstate.FAKE_PATH.unlink(missing_ok=True), lockstate.forget()))
        rec = Recorder({"content": [tool("t1", "type", {"text": "my password"})], "stop_reason": "tool_use"}, END, on_call=on_call)
        be = P.AnthropicComputerUse(transport=rec, key_lookup=keys)
        res, hud, act = run(be)
        self.assertEqual(act.calls, [], "nothing was typed into the lock screen")
        block = rec.calls[1]["messages"][2]["content"][0]
        self.assertTrue(block["is_error"] and "locked" in block["content"], block)
        self.assertEqual(res["status"], "done")

    def test_terminal_command_is_gated_for_text_planner(self):
        replies = iter(['{"action":"type","element_id":"e1","text":"rm -rf ~/build","submit":true,"say":"Cleaning"}',
                        '{"action":"done","text":"Cleaned","say":"Done"}'])
        be = P.TextOnlyPlanner(complete=lambda m, s, sc: (next(replies), "ollama:qwen3"))
        res, hud, act = run(be, st=state("foot"), pol=policy(mode="local", shots=False), hud=FakeHud(decisions=["approve"]))
        self.assertEqual(len(hud.confirms), 1)
        self.assertEqual(act.calls[0][0], "type_into_element")
        self.assertEqual(res["status"], "done")

    @staticmethod
    def _reply_when_asked(hud, text):
        def worker():
            deadline = time.monotonic() + 10.0
            while time.monotonic() < deadline:
                if hud.extra.get("paused_reason") == "question":
                    PL.reply(text)
                    return
                time.sleep(0.01)
            PL.reply(text)
        th = threading.Thread(target=worker, daemon=True)
        th.start()
        return th

    def test_question_waits_for_reply(self):
        replies = iter(['{"action":"ask_user","text":"Which account?","say":"Need input"}',
                        '{"action":"done","text":"Used work","say":"Done"}'])
        seen = []

        def complete(m, s, sc):
            seen.append(m[0]["content"])
            return next(replies), "ollama:qwen3"
        hud = FakeHud()
        th = self._reply_when_asked(hud, "the work one")
        be = P.TextOnlyPlanner(complete=complete)
        res, _hud, _act = run(be, hud=hud, pol=policy(mode="local", shots=False))
        th.join(2)
        self.assertEqual(res["status"], "done")
        self.assertIn("the work one", seen[1])

    def test_background_needs_foreground(self):
        replies = iter(['{"action":"key","text":"Ctrl+S","say":"Saving"}'])
        be = P.TextOnlyPlanner(complete=lambda m, s, sc: (next(replies), "ollama:qwen3"))
        monitor = HumanOverrideMonitor(enable_mouse_takeover=False, pause_on_takeover=True)
        hud = FakeHud()

        def abort_once_paused():
            deadline = time.monotonic() + 10.0
            while time.monotonic() < deadline:
                if any("foreground" in str(u.get("caption", "")).lower() for u in hud.updates):
                    break
                time.sleep(0.02)
            monitor.trigger_abort("test stop")

        t = threading.Thread(target=abort_once_paused, daemon=True)
        t.start()
        res, hud, act = run(be, hud=hud, monitor=monitor, pol=policy(mode="local", shots=False), background=True)
        t.join(timeout=2.0)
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


    # ---- hand-offs: "Something needs you" -------------------------------------------------
    def _auto_continue(self, accept=True, delay=0.05, hud=None):
        """Plays the person: waits for a hand-off, presses "I'll handle it", then Continue."""
        seen = {}

        def worker():
            t_end = time.time() + 5
            while time.time() < t_end:
                try:
                    d = json.loads(PAUSE_FLAG_PATH.read_text())
                except Exception:
                    time.sleep(0.01)
                    continue
                if d.get("reason") == "handoff":
                    seen.setdefault("reasons", []).append(d.get("detail", ""))
                    if accept:
                        self.assertTrue(PL.accept_handoff())
                        if hud is not None:
                            wait_end = time.time() + 1.5
                            while time.time() < wait_end and not any(
                                str(u.get("caption", "")).startswith("Your turn") for u in list(hud.updates)
                            ):
                                time.sleep(0.01)
                        else:
                            time.sleep(delay)
                        seen["accepted"] = json.loads(PAUSE_FLAG_PATH.read_text()).get("accepted")
                    PL.handback()
                    return
                time.sleep(0.01)
        th = threading.Thread(target=worker, daemon=True)
        th.start()
        return seen, th

    def test_sign_in_page_hands_off_then_resumes_with_plan(self):
        signed_in = {"v": False}
        pw = UIElement(id="e3", role="password text", name="Password", rect=Rect(100, 200, 300, 30), editable=True, sensitive=True)

        def observe(**_k):
            st = state()
            if not signed_in["v"]:
                st.elements.append(pw)
            return st
        seen_msgs = []
        replies = iter(['{"action":"done","text":"Sent","say":"Done"}'])

        def complete(m, s, sc):
            seen_msgs.append(m[0]["content"])
            return next(replies), "ollama:qwen3"
        hud = FakeHud()
        seen, th = self._auto_continue(hud=hud)
        orig_handback = PL.handback

        def handback_and_sign_in():
            signed_in["v"] = True
            return orig_handback()
        PL.handback = handback_and_sign_in
        try:
            res = PL.run_native_task("send the mail", P.TextOnlyPlanner(complete=complete), "", hud=hud,
                                     monitor=HumanOverrideMonitor(enable_mouse_takeover=False, pause_on_takeover=True),
                                     actuator=FakeActuator(), policy=policy(mode="local", shots=False), steps_limit=1,
                                     confirm_enabled=True, observe_override=observe, sleep=lambda s: time.sleep(min(s, 0.01)))
        finally:
            PL.handback = orig_handback
        th.join(2)
        self.assertEqual(res["status"], "done", res)           # hand-off did not use up the only step
        self.assertTrue(seen.get("accepted"))
        self.assertIn("sign in", seen["reasons"][0])
        self.assertEqual(len(seen_msgs), 1)                     # never asked the model while the user had it
        self.assertIn("dealt with this themselves", seen_msgs[0])
        self.assertIn("Do not start over", seen_msgs[0])
        self.assertTrue(any(str(u.get("caption", "")).startswith("Something needs you") for u in hud.updates))
        self.assertTrue(any(str(u.get("caption", "")).startswith("Your turn") for u in hud.updates))
        self.assertEqual(hud.confirms, [])

    def test_your_turn_is_shown_when_accepted_before_the_wait_begins(self):
        # "I'll handle it" pressed before the pause loop first looked: it used to count as already announced
        hud = FakeHud()

        class Accepted:
            aborted = False
            looks = 0

            def pause_info(self):
                return {"reason": "handoff", "detail": "sign in", "accepted": True}

            def is_paused(self):
                self.looks += 1
                return self.looks < 3
        PL.wait_paused(Accepted(), hud, None, 1, 3, sleep=lambda s: None)
        self.assertEqual([u["caption"] for u in hud.updates if "caption" in u],
                         ["Something needs you: sign in", "Your turn: sign in"])

    def test_same_window_is_not_handed_off_twice(self):
        pw = UIElement(id="e3", role="password text", name="Password", rect=Rect(100, 200, 300, 30), editable=True, sensitive=True)
        st = state()
        st.elements.append(pw)
        replies = iter(['{"action":"done","text":"ok","say":"Done"}'])
        seen, th = self._auto_continue(accept=False)
        res, hud, _a = run(P.TextOnlyPlanner(complete=lambda m, s, sc: (next(replies), "ollama:qwen3")),
                           st=st, pol=policy(mode="local", shots=False))
        th.join(2)
        self.assertEqual(res["status"], "done")
        self.assertEqual(len(seen["reasons"]), 1)

    def test_never_types_into_password_field(self):
        pw = UIElement(id="e3", role="password text", name="Password", rect=Rect(100, 200, 300, 30), editable=True, sensitive=True)
        st = state()
        st.elements.append(pw)
        st.active_window["address"] = ""
        st.active_window["title"] = ""
        replies = iter(['{"action":"type","element_id":"e3","text":"hunter2","say":"Typing"}',
                        '{"action":"done","text":"ok","say":"Done"}'])
        # Simulate: the observation-time hand-off was already dismissed for this window
        with unittest.mock.patch.object(PL, "detect_handoff", lambda *a, **k: None):
            seen, th = self._auto_continue(accept=False)
            res, hud, act = run(P.TextOnlyPlanner(complete=lambda m, s, sc: (next(replies), "ollama:qwen3")),
                                st=st, pol=policy(mode="local", shots=False))
            th.join(2)
        self.assertEqual(act.calls, [])
        self.assertEqual(hud.confirms, [])
        self.assertIn("password", seen["reasons"][0].lower())
        self.assertEqual(res["status"], "done")

    def test_stuck_twice_hands_off_instead_of_flailing(self):
        class FailingActuator(FakeActuator):
            def __getattr__(self, name):
                def f(*a, **kw):
                    self.calls.append((name, a, kw))
                    return False, "the button did nothing"
                return f
        replies = iter(['{"action":"click","element_id":"b2","say":"Click"}'] * 2 + ['{"action":"done","text":"ok","say":"Done"}'])
        seen, th = self._auto_continue()
        hud = FakeHud(decisions=["approve", "approve"])
        res, _h, act = run(P.TextOnlyPlanner(complete=lambda m, s, sc: (next(replies), "ollama:qwen3")),
                           hud=hud, act=FailingActuator(), pol=policy(mode="local", shots=False))
        th.join(2)
        self.assertIn("stuck", seen["reasons"][0])
        self.assertEqual(res["status"], "done")

    def test_repeating_the_same_step_is_nudged_then_handed_off(self):
        # A step that "succeeds" but changes nothing (focus stolen straight back) must not burn every step.
        seen_prompts = []

        def complete(m, s, sc):
            seen_prompts.append(m[0]["content"])
            if len(seen_prompts) > 5:
                return '{"action":"done","text":"ok","say":"Done"}', "ollama:qwen3"
            return '{"action":"focus_window","target":"firefox","say":"Switch"}', "ollama:qwen3"
        seen, th = self._auto_continue()
        res, _h, _a = run(P.TextOnlyPlanner(complete=complete), pol=policy(mode="local", shots=False), steps=12)
        th.join(2)
        self.assertTrue(any("did not change" in p for p in seen_prompts[3:]))
        self.assertIn("repeating", seen.get("reasons", [""])[0])
        self.assertEqual(res["status"], "done")

    def test_step_limit_asks_to_keep_going(self):
        n = {"i": 0}

        def complete(m, s, sc):
            n["i"] += 1
            if n["i"] > 3:
                return '{"action":"done","text":"finished","say":"Done"}', "ollama:qwen3"
            return '{"action":"scroll","direction":"down","say":"Scroll %d"}' % n["i"], "ollama:qwen3"
        hud = FakeHud()
        th = self._reply_when_asked(hud, "yes keep going")
        res, _h, _a = run(P.TextOnlyPlanner(complete=complete), hud=hud, pol=policy(mode="local", shots=False), steps=2)
        th.join(2)
        self.assertEqual(res["status"], "done")

    def test_step_limit_no_stops_with_clear_message(self):
        complete = lambda m, s, sc: ('{"action":"scroll","direction":"down","say":"Scroll"}', "ollama:qwen3")
        hud = FakeHud()
        th = self._reply_when_asked(hud, "no")
        res, _h, _a = run(P.TextOnlyPlanner(complete=complete), hud=hud, pol=policy(mode="local", shots=False), steps=2)
        th.join(2)
        self.assertEqual(res["status"], "max_steps")
        self.assertIn("step limit (2)", res["summary"])

    def test_routine_steps_do_not_ask(self):
        replies = iter(['{"action":"click","element_id":"e1","say":"Focus search"}',
                        '{"action":"type","element_id":"e1","text":"invoices","say":"Search"}',
                        '{"action":"done","text":"ok","say":"Done"}'])
        st = state()
        st.active_window["title"] = "Sign in - Mail"  # sensitive-looking title, no password field on screen
        res, hud, act = run(P.TextOnlyPlanner(complete=lambda m, s, sc: (next(replies), "ollama:qwen3")),
                            st=st, pol=policy(mode="local", shots=False))
        self.assertEqual(res["status"], "done")
        self.assertEqual(len(hud.confirms), 1)                  # typing on a sign-in page still asks; the click didn't


class VerifierLoopTests(unittest.TestCase):
    """The cheap verifier (computer.verifier) inside the loop: fewer model calls, notes only when something is wrong."""

    def setUp(self):
        PAUSE_FLAG_PATH.unlink(missing_ok=True)
        (PL.RUNTIME_DIR / "abort").unlink(missing_ok=True)

    def _run(self, goal, replies, states, steps=4):
        seen = []
        it = iter(replies)

        def complete(m, s, sc):
            seen.append(m[-1]["content"] if isinstance(m[-1]["content"], str) else str(m[-1]["content"]))
            return next(it), "ollama:qwen3"
        seq = list(states)

        def observe(**_k):
            return seq.pop(0) if len(seq) > 1 else seq[0]
        hud = FakeHud()
        res = PL.run_native_task(goal, P.TextOnlyPlanner(complete=complete), "", hud=hud,
                                 monitor=HumanOverrideMonitor(enable_mouse_takeover=False, pause_on_takeover=True),
                                 actuator=FakeActuator(), policy=policy(mode="local", shots=False), steps_limit=steps,
                                 confirm_enabled=True, observe_override=observe, sleep=lambda s: time.sleep(min(s, 0.01)))
        return res, seen

    def test_open_only_goal_finishes_without_asking_the_model_again(self):
        before = state("kitty")
        after = state("firefox")
        after.windows = before.windows + after.windows
        res, seen = self._run("open firefox", ['{"action":"open_app","target":"firefox","say":"Opening Firefox"}'], [before, after])
        self.assertEqual(res["status"], "done", res)
        self.assertEqual(len(seen), 1)                      # one model call, not two
        self.assertIn("in front", res["summary"])

    def test_longer_goal_still_asks_the_model_to_confirm(self):
        before, after = state("kitty"), state("firefox")
        res, seen = self._run("open firefox and search for cats",
                              ['{"action":"open_app","target":"firefox","say":"Opening Firefox"}',
                               '{"action":"done","text":"ok","say":"Done"}'], [before, after])
        self.assertEqual(res["status"], "done", res)
        self.assertEqual(len(seen), 2)

    def test_an_action_that_changed_nothing_gets_a_note_and_a_look(self):
        rich = state()
        rich.elements.append(UIElement(id="e3", role="label", name="Inbox", rect=Rect(100, 300, 80, 20)))
        res, seen = self._run("send the mail",
                              ['{"action":"click","element_id":"e1","say":"Click search"}', '{"action":"done","text":"ok","say":"Done"}'],
                              [rich, rich])
        self.assertEqual(res["status"], "done", res)
        self.assertIn("changed nothing", seen[1])


class ChangeOfPlanTests(unittest.TestCase):
    """What the person says while Pilot works: steer the task, cancel it, or (inside a plan) hand back."""

    def setUp(self):
        import pathlib
        import tempfile
        from computer import amend
        self.am = amend
        self.tmp = tempfile.TemporaryDirectory()
        d = pathlib.Path(self.tmp.name)
        self.p = [unittest.mock.patch.object(amend, n, d / f) for n, f in
                  (("AMEND", "amend.jsonl"), ("CURSOR", "amend.cursor"), ("SPEAKING", "speaking.json"))]
        for x in self.p:
            x.start()

    def tearDown(self):
        for x in self.p:
            x.stop()
        self.am.IN_PLAN = False
        self.tmp.cleanup()

    def test_change_mid_task_steers_it(self):
        prompts = []
        replies = iter(['{"action":"scroll","direction":"down","say":"Look"}',
                        '{"action":"done","text":"ok","say":"Done"}'])

        def complete(m, s, sc):
            prompts.append(m[-1]["content"])
            if len(prompts) == 1:
                self.am.post("no, Priya instead", "amend")
            return next(replies), "ollama:qwen3"
        res, _h, _a = run(P.TextOnlyPlanner(complete=complete), pol=policy(mode="local", shots=False))
        self.assertEqual(res["status"], "done")
        self.assertIn("no, Priya instead", prompts[1])
        self.assertTrue(any("changed the request" in h for h in res["history"]))

    def test_scrap_that_cancels(self):
        def complete(m, s, sc):
            self.am.post("scrap that")
            return '{"action":"scroll","direction":"down","say":"Look"}', "ollama:qwen3"
        res, _h, _a = run(P.TextOnlyPlanner(complete=complete), pol=policy(mode="local", shots=False))
        self.assertEqual(res["status"], "cancelled")

    def test_inside_a_plan_the_step_hands_back(self):
        self.am.IN_PLAN = True

        def complete(m, s, sc):
            self.am.post("make it Friday")
            return '{"action":"scroll","direction":"down","say":"Look"}', "ollama:qwen3"
        res, _h, _a = run(P.TextOnlyPlanner(complete=complete), pol=policy(mode="local", shots=False))
        self.assertEqual(res["status"], "amended")
        self.assertEqual([c["text"] for c in self.am.take()], ["make it Friday"])   # left for the planner


class FocusVerifyTests(unittest.TestCase):
    """focus_window trusts what Hyprland reports as active, not the dispatch's "ok"."""
    WINS = [{"address": "0xa", "class": "ladybird", "title": "Chat"},
            {"address": "0xb", "class": "ghostty", "title": "Terminal"}]

    def _run(self, active_after):
        from computer import actuator as A
        act = A.WaylandActuator.__new__(A.WaylandActuator)
        act.dry_run = False
        with unittest.mock.patch.object(A, "hypr_dispatch", return_value=(True, "ok")), \
             unittest.mock.patch.object(A, "hypr_request", return_value={"address": active_after, "class":
                                        "ladybird" if active_after == "0xa" else "ghostty"}), \
             unittest.mock.patch.object(A.time, "sleep", lambda s: None):
            return A.WaylandActuator.focus_window(act, "ladybird", self.WINS)

    def test_real_focus_is_ok(self):
        self.assertTrue(self._run("0xa")[0])

    def test_stolen_focus_is_reported_not_ok(self):
        ok, msg = self._run("0xb")
        self.assertFalse(ok)
        self.assertIn("took focus straight back", msg)


class HandoffDetectTests(unittest.TestCase):
    def test_detect(self):
        from computer.safety import detect_handoff
        st = state()
        self.assertIsNone(detect_handoff(st.active_window, st.elements, st.windows))
        polkit = {"class": "hyprpolkitagent", "title": "Authentication Required"}
        self.assertEqual(detect_handoff(st.active_window, st.elements, st.windows + [polkit])[0], "password_prompt")
        cap = st.elements + [UIElement(id="x", role="frame", name="reCAPTCHA", rect=Rect(0, 0, 10, 10))]
        self.assertEqual(detect_handoff(st.active_window, cap)[0], "captcha")
        code = st.elements + [UIElement(id="c", role="label", name="Enter the verification code", rect=Rect(0, 0, 9, 9))]
        self.assertEqual(detect_handoff(st.active_window, code)[0], "two_factor")
        pw = st.elements + [UIElement(id="p", role="password text", name="Password", rect=Rect(0, 0, 9, 9), editable=True)]
        self.assertEqual(detect_handoff(st.active_window, pw)[0], "sign_in")

    def test_routine_click_in_sensitive_window_is_not_gated(self):
        from computer.safety import classify_action_safety
        win = {"class": "firefox", "title": "Sign in - Mail"}
        self.assertFalse(classify_action_safety("click", {"target": "Next"}, active_window=win)[0])
        self.assertTrue(classify_action_safety("click", {"target": "Delete account"}, active_window=win)[0])
        self.assertTrue(classify_action_safety("type", {"text": "x"}, active_window=win)[0])


class TakeoverThresholdTests(unittest.TestCase):
    def setUp(self):
        PAUSE_FLAG_PATH.unlink(missing_ok=True)

    def test_small_nudges_never_take_over(self):
        m = HumanOverrideMonitor(pause_on_takeover=True)
        exp, t = (500, 500), 100.0
        m._expected_pos = exp
        for i in range(30):                                     # 12 px jitter, many polls
            self.assertEqual(m._judge_movement((512, 500), exp, t + i * 0.04), 0)
        self.assertEqual(m._expected_pos, (512, 500))           # came to rest -> new baseline
        for dx in (20, 25, 30):                                 # second nudge measured from the new baseline
            self.assertEqual(m._judge_movement((512 + dx, 500), (512, 500), t + 2), 0)

    def test_brief_flick_is_ignored_but_deliberate_move_counts(self):
        m = HumanOverrideMonitor(pause_on_takeover=True)
        self.assertEqual(m.threshold_px, 180.0)
        self.assertEqual(m.sustain_polls, 5)
        exp = (500, 500)
        # 85 px casual nudge over many polls must never trigger takeover
        for i in range(10):
            self.assertEqual(m._judge_movement((585, 500), exp, 1.0 + i * 0.04), 0)
        # Brief flick >= 180 px that returns before sustain_polls resets cleanly
        self.assertEqual(m._judge_movement((700, 500), exp, 2.0), 0)
        self.assertEqual(m._judge_movement((500, 500), exp, 2.04), 0)   # flick back: reset
        # Deliberate sustained >= 180 px move across 5 consecutive polls triggers takeover
        for i in range(4):
            self.assertEqual(m._judge_movement((700 + i * 10, 520), exp, 2.08 + i * 0.04), 0)
        self.assertGreaterEqual(m._judge_movement((740, 520), exp, 2.24), 180)

    def test_explicit_threshold_constructor_remains_compatible(self):
        m = HumanOverrideMonitor(threshold_px=40.0, sustain_polls=3, pause_on_takeover=True)
        exp = (500, 500)
        self.assertEqual(m._judge_movement((560, 500), exp, 1.0), 0)
        self.assertEqual(m._judge_movement((570, 500), exp, 1.04), 0)
        self.assertGreaterEqual(m._judge_movement((580, 500), exp, 1.08), 40)



class ControlOwnerTests(unittest.TestCase):
    """One clear owner at a time, sticky; Pilot never fights for control."""

    def setUp(self):
        from computer import control as CT
        self.CT = CT
        CT.CONTROL_PATH.unlink(missing_ok=True)
        PAUSE_FLAG_PATH.unlink(missing_ok=True)
        (PL.RUNTIME_DIR / "abort").unlink(missing_ok=True)
        import subprocess
        self.other = subprocess.Popen([sys.executable, "-c", "import time; time.sleep(30)"])

    def tearDown(self):
        self.other.kill()
        self.other.wait()
        self.CT.CONTROL_PATH.unlink(missing_ok=True)
        PAUSE_FLAG_PATH.unlink(missing_ok=True)

    def _tool_holds(self, name="voice"):
        self.CT._write({"owner": name, "since": time.time(), "reason": "test", "pid": self.other.pid})

    def test_pilot_waits_for_another_tool_and_never_acts_meanwhile(self):
        self._tool_holds("macro-recorder")
        replies = iter(['{"action":"click","element_id":"e1","say":"Click"}', '{"action":"done","text":"ok","say":"Done"}'])
        calls_while_blocked = []
        act = FakeActuator()

        def release_later():
            time.sleep(0.25)
            calls_while_blocked.extend(act.calls)
            self.CT.CONTROL_PATH.unlink(missing_ok=True)
        threading.Thread(target=release_later, daemon=True).start()
        res, hud, act = run(P.TextOnlyPlanner(complete=lambda m, s, sc: (next(replies), "ollama:qwen3")),
                            act=act, pol=policy(mode="local", shots=False))
        self.assertEqual(calls_while_blocked, [])
        self.assertTrue(any("Waiting: The macro recorder is in control" in str(u.get("caption", "")) for u in hud.updates))
        self.assertEqual(res["status"], "done")
        self.assertIsNone(self.CT.read())                        # released when finished

    def test_tools_wait_for_pilot_but_never_for_the_person(self):
        self.CT._write({"owner": "pilot", "since": time.time(), "pid": self.other.pid})
        self.assertTrue(self.CT.blocks(self.CT.read(), "voice"))
        self.assertFalse(self.CT.acquire("voice", wait=False))
        self.CT._write({"owner": "user", "since": time.time(), "yielded_by": self.other.pid})
        self.assertFalse(self.CT.blocks(self.CT.read(), "voice"))
        self.assertTrue(self.CT.blocks(self.CT.read(), "pilot"))
        self.assertTrue(self.CT.acquire("voice", wait=False))
        self.CT.release("voice")
        self.assertEqual(self.CT.read()["owner"], "user")         # previous owner restored

    def test_stale_records_are_ignored(self):
        self.other.kill()
        self.other.wait()
        self._tool_holds("mcp")
        self.assertIsNone(self.CT.read())
        self.assertTrue(self.CT.acquire("pilot", wait=False))

    def test_take_over_is_sticky_until_hand_back(self):
        from computer import pilot_loop
        self.assertTrue(self.CT.acquire("pilot", wait=False))
        mon = HumanOverrideMonitor(enable_mouse_takeover=False, pause_on_takeover=True)
        mon.request_pause("takeover", "You moved the mouse")
        self.assertEqual(self.CT.read()["owner"], "user")
        reminders = []
        orig = (pilot_loop.REMIND_AFTER_S, pilot_loop._remind)
        pilot_loop.REMIND_AFTER_S, pilot_loop._remind = 0.05, lambda *a: reminders.append(a)
        try:
            th = threading.Timer(0.6, lambda: mon.trigger_abort("test over"))
            th.start()
            note = PL.wait_paused(mon, FakeHud(), None, 1, 5, sleep=lambda s: time.sleep(0.01))
        finally:
            pilot_loop.REMIND_AFTER_S, pilot_loop._remind = orig
        self.assertEqual(note, "")                               # never resumed by itself in 0.6 s
        self.assertTrue(PAUSE_FLAG_PATH.exists())
        self.assertEqual(len(reminders), 1)                      # a reminder, not a timeout
        (PL.RUNTIME_DIR / "abort").unlink(missing_ok=True)

    def test_hand_back_gives_control_back_and_resumes_at_once(self):
        self.assertTrue(self.CT.acquire("pilot", wait=False))
        mon = HumanOverrideMonitor(enable_mouse_takeover=False, pause_on_takeover=True)
        mon.request_pause("takeover", "You moved the mouse")
        hud = FakeHud()
        def handback_once_paused():
            deadline = time.monotonic() + 5.0
            while time.monotonic() < deadline:
                if any("Hand back when ready" in str(u.get("caption", "")) for u in list(hud.updates)):
                    break
                time.sleep(0.01)
            PL.handback()
        th = threading.Thread(target=handback_once_paused, daemon=True)
        th.start()
        t0 = time.monotonic()
        note = PL.wait_paused(mon, hud, None, 1, 5, sleep=lambda s: time.sleep(0.01))
        th.join(2)
        self.assertLess(time.monotonic() - t0, 0.5)
        self.assertIn("took over", note)
        self.assertEqual(self.CT.read()["owner"], "pilot")
        self.assertEqual(hud.extra.get("control"), "pilot")
        self.assertTrue(any("Hand back when ready" in str(u.get("caption", "")) for u in hud.updates))


class FalseTakeoverTests(unittest.TestCase):
    """Pilot's own input, focus warps and the hand leaving a button must never count as a take-over."""

    def test_own_input_and_focus_warps_are_ignored(self):
        m = HumanOverrideMonitor(pause_on_takeover=True)
        m._expected_pos = (100, 100)
        t = time.monotonic() + 5
        with m.own_input(settle_s=0.5):
            for i in range(10):   # Pilot's glide + Hyprland warping the pointer to a focused window
                self.assertEqual(m._poll(t + i * 0.04, (100 + 90 * i, 100 + 40 * i)), 0)
        self.assertEqual(m._poll(time.monotonic() + 0.1, (960, 540)), 0)   # still settling
        m._follow_until = 0
        base = m._expected_pos
        self.assertEqual(m._poll(time.monotonic() + 1, base), 0)

    def test_actuator_marks_every_action_as_own_input(self):
        from computer.actuator import WaylandActuator
        m = HumanOverrideMonitor(pause_on_takeover=True)
        seen = []
        act = WaylandActuator(monitor=m, dry_run=True)
        orig = m.begin_own_input
        m.begin_own_input = lambda: (seen.append(1), orig())
        for call in (lambda: act.click(10, 10), lambda: act.press_key("Ctrl+L"), lambda: act.focus_window("x", []),
                     lambda: act.open_url("https://example.org"), lambda: act.scroll("down", 2, pos=(5, 5))):
            call()
        self.assertGreaterEqual(len(seen), 5)   # nested calls (click -> move_cursor) count too
        self.assertEqual(m._own, 0)

    def test_hand_leaving_the_button_after_resume_is_ignored(self):
        m = HumanOverrideMonitor(pause_on_takeover=True)
        m._expected_pos = (500, 500)
        m.follow_cursor_for(1.5)       # what the watch loop does after Approve / Hand back
        now = time.monotonic()
        for i, x in enumerate(range(500, 800, 30)):
            self.assertEqual(m._poll(now + i * 0.04, (x, 500)), 0)
        m._follow_until = 0
        m._ai_moving_until = 0
        later = time.monotonic() + 3
        got = [m._poll(later + i * 0.04, (980, 640)) for i in range(6)]
        self.assertTrue(any(got))      # but a deliberate move afterwards is a real take-over

    def test_pause_requested_on_real_takeover_hands_control_to_the_person(self):
        from computer import control as CT
        CT.CONTROL_PATH.unlink(missing_ok=True)
        CT.acquire("pilot", wait=False)
        m = HumanOverrideMonitor(pause_on_takeover=True)
        m.request_pause("takeover", "You moved the mouse (90px)")
        self.assertEqual(CT.read()["owner"], "user")
        PL.handback()
        self.assertEqual(CT.read()["owner"], "pilot")
        CT.CONTROL_PATH.unlink(missing_ok=True)
        PAUSE_FLAG_PATH.unlink(missing_ok=True)

class TaskReapTests(unittest.TestCase):
    def test_dead_runs_are_marked_stopped(self):
        import subprocess
        dead = subprocess.Popen([sys.executable, "-c", "pass"])
        dead.wait()
        now = time.time()
        PL._write_json(PL.TASK_INDEX, [
            {"id": "a", "goal": "x", "status": "running", "pid": dead.pid, "updated": now},
            {"id": "b", "goal": "y", "status": "paused", "pid": os.getpid(), "updated": now - 99999},
            {"id": "c", "goal": "z", "status": "running", "updated": now - 3600},
            {"id": "d", "goal": "w", "status": "done", "updated": now}])
        st = {t["id"]: t["status"] for t in PL.load_tasks()}
        self.assertEqual(st, {"a": "aborted", "b": "paused", "c": "aborted", "d": "done"})
        self.assertEqual(json.loads(PL.TASK_INDEX.read_text())[0]["status"], "aborted")
        PL.TASK_INDEX.unlink()

class TokenSavingTests(unittest.TestCase):
    """Token-frugal Pilot: counts per task, pictures only when needed, unchanged screens flagged."""

    class Seen(P.PilotProvider):
        id = "fake-sub"
        kind = "subscription"
        route_provider = "fake-sub"
        needs_screenshot = False
        coordinate_space = "elements"

        def __init__(self, replies, usage):
            super().__init__(model="small")
            self.replies, self.usage, self.seen = list(replies), usage, []

        def _step(self, session, obs):
            self.seen.append(obs.screen_unchanged)
            a = self.replies.pop(0)
            res = P.StepResult(actions=[] if a == "done" else [P.PilotAction("key", text="Ctrl+L")],
                               label="fake", done=a == "done", message="ok")
            res.usage = dict(self.usage)
            return res

    def test_tokens_per_task_on_row_and_in_usage_log(self):
        from ai import usage as au
        be = self.Seen(["key", "key", "done"], {"input_tokens": 100, "cache_read_input_tokens": 400,
                                                 "output_tokens": 20})
        res, _hud, _act = run(be)
        self.assertTrue(res["ok"], res)
        row = next(t for t in PL.load_tasks(reap=False) if t["id"] == res["task_id"])
        self.assertEqual(row["tokens"], {"in": 1500, "out": 60, "cached": 1200, "calls": 3, "estimated": False})
        mine = [r for r in au.read_log() if r.get("session") == res["task_id"]]
        self.assertEqual(len(mine), 3)
        self.assertEqual({(r["provider"], r["job"], r["src"], r["in"], r["out"]) for r in mine},
                         {("fake-sub", "computer", "pilot", 500, 20)})
        self.assertFalse(any("text" in r or "prompt" in r for r in mine))   # counts only
        self.assertEqual(be.seen, [False, True, True])                      # same screen each step

    def test_failed_step_moves_the_task_to_a_bigger_model(self):
        class Esc(self.Seen):
            def __init__(self, *a):
                super().__init__(*a)
                self.why = []

            def escalate(self, session, why=""):
                self.why.append(why)
                return len(self.why) == 1
        be = Esc(["key", "done"], {})
        act = FakeActuator()
        act.press_key = lambda *a, **k: (False, "the key did nothing")
        res, _h, _a = run(be, act=act)
        self.assertEqual(be.why[:1], ["step failed"])
        steps = (PL.TASKS_DIR / res["task_id"] / "steps.jsonl").read_text()
        self.assertIn("stronger model", steps)

    def test_opt_in_training_keeps_only_obuntu_ui_steps(self):
        from computer import trainrec
        trainrec.delete_all()
        trainrec.set_enabled(True)
        try:
            st = state()
            st.elements.append(UIElement(id="u1", role="page tab", name="Usage & tools", rect=Rect(800, 160, 110, 30),
                                         source="obuntu-ui"))
            replies = iter(['{"action":"click","element_id":"u1","say":"Open usage"}',
                            '{"action":"click","element_id":"b2","say":"Send"}',
                            '{"action":"done","text":"ok","say":"Done"}'])
            be = P.TextOnlyPlanner(complete=lambda m, s_, sc: (next(replies), "ollama:qwen3"))
            res, _h, _a = run(be, st=st)
            rows = trainrec.episodes()
            self.assertEqual(len(rows), 1)
            self.assertEqual([x["action"]["target"]["name"] for x in rows[0]["steps"]], ["Usage & tools"])
            self.assertNotIn("Mail", json.dumps(rows[0]))          # the app's window title never kept
        finally:
            trainrec.set_enabled(False)
            trainrec.delete_all()

    def test_text_planner_usage_is_not_logged_twice(self):
        replies = iter(['{"action":"done","text":"ok","say":"Done"}'])
        be = P.TextOnlyPlanner(complete=lambda m, s, sc: (next(replies), "ollama:qwen3"))
        be._injected = False          # as in real use: chat_complete has logged the call already
        be._ready = lambda: (True, "ready")   # don't depend on a real local model being installed (CI has none)
        from ai import usage as au
        before = len(au.read_log())
        res, _h, _a = run(be)
        row = next(t for t in PL.load_tasks(reap=False) if t["id"] == res["task_id"])
        self.assertIn("tokens", row, {"result": res, "row": row})   # shows why if a step never reached the model
        self.assertTrue(row["tokens"]["estimated"])
        self.assertGreater(row["tokens"]["in"], 0)
        self.assertEqual(len(au.read_log()), before)

    def test_picture_only_when_the_tree_is_thin(self):
        sub = P.ClaudeSubscription()
        rich = state()
        rich.elements = [UIElement(id=f"e{i}", role="push button", name=f"B{i}", rect=Rect(i * 40, 0, 30, 30))
                         for i in range(10)]
        thin = state()
        shots = policy(shots=True)
        self.assertFalse(PL._wants_image(sub, shots, rich))                         # tree says enough
        self.assertTrue(PL._wants_image(sub, shots, thin))                          # 2 elements: look
        self.assertTrue(PL._wants_image(sub, shots, rich, need_look=True))          # last step failed
        self.assertTrue(PL._wants_image(sub, shots, rich, sticky=True))             # keep one session mode
        self.assertFalse(PL._wants_image(sub, policy(shots=False), thin))           # policy wins
        self.assertTrue(PL._wants_image(P.AnthropicComputerUse(), shots, rich))     # native tool needs it
        self.assertFalse(PL._wants_image(P.TextOnlyPlanner(), shots, thin))
        self.assertTrue(PL._wants_image(P.LocalVisionPilot(), policy(shots=False), thin))  # on-device

    def test_screen_signature(self):
        a = PL.screen_signature("<screen>x</screen>", "ab")
        self.assertEqual(a, PL.screen_signature("<screen>x</screen>", "ab"))
        self.assertNotEqual(a, PL.screen_signature("<screen>x</screen>", "ac"))
        self.assertNotEqual(a, PL.screen_signature("<screen>y</screen>", "ab"))
        bar1 = '  [u9] button "Stop computer pilot, PILOT 1/20"\n  [u11] button "Processor 24%, memory 22%"\n  [e1] button "Send"'
        bar2 = '  [u9] button "Stop computer pilot, PILOT 2/20"\n  [u11] button "Processor 41%, memory 23%"\n  [e1] button "Send"'
        self.assertEqual(PL.screen_signature(bar1, "ab"), PL.screen_signature(bar2, "ab"))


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


class CloudScreenshotGuardTests(unittest.TestCase):
    """Teams, chat, mail and password managers on the captured workspace: no picture and no text
    from them ever reaches a cloud backend, even with allow_cloud_screenshots = true."""

    PNG = None

    class Cloud(P.PilotProvider):
        id = "fake-sub"
        kind = "subscription"
        route_provider = "fake-sub"
        needs_screenshot = False
        coordinate_space = "elements"

        def __init__(self):
            super().__init__(model="small")
            self.images, self.texts, self.blocked, self.paths = [], [], [], []

        def _step(self, session, obs):
            self.images.append(obs.screenshot_b64)
            self.paths.append(bool(obs.screenshot_path) and pathlib.Path(obs.screenshot_path).is_file())
            self.texts.append(obs.a11y_text)
            self.blocked.append(list(obs.blocked_apps))
            return P.StepResult(actions=[], label="fake", done=True, message="ok")

    class Local(Cloud):
        id = "fake-local"
        kind = "local"
        route_provider = ""

    @classmethod
    def setUpClass(cls):
        from PIL import Image
        cls.PNG = str(pathlib.Path(_TMP) / "shot.png")
        Image.new("RGB", (64, 64), (200, 30, 30)).save(cls.PNG)

    def setUp(self):
        PAUSE_FLAG_PATH.unlink(missing_ok=True)
        (PL.RUNTIME_DIR / "abort").unlink(missing_ok=True)
        self.captures = 0
        # the learned "text-only first" shortcut must not decide whether a screenshot is attempted here
        pat = unittest.mock.patch("ai.cascade.config", return_value={"enabled": False, "verify": False})
        pat.start()
        self.addCleanup(pat.stop)
        # sign-in / password-manager windows also trigger the separate hand-off pause; this class tests the guard
        pat2 = unittest.mock.patch.object(PL, "detect_handoff", return_value=None)
        pat2.start()
        self.addCleanup(pat2.stop)

    def capture(self, _mon):
        self.captures += 1
        fresh = str(pathlib.Path(_TMP) / f"cap{self.captures}-{time.monotonic_ns()}.png")   # the loop deletes what it captured
        shutil.copy(self.PNG, fresh)
        return fresh, Rect(0, 0, 64, 64)

    @staticmethod
    def win(addr, cls, title, ws="1", focused=False):
        return {"address": addr, "class": cls, "title": title, "pid": 1, "workspace": ws,
                "x": 0, "y": 0, "w": 900, "h": 900, "focused": focused}

    def scene(self, active, *others):
        st = state()
        st.windows = [dict(active, focused=True)] + [dict(o) for o in others]
        st.active_window = dict(active)
        st.monitors[0]["workspace"] = "1"
        return st

    def go(self, be, st, pol=None):
        # a real Pilot capture path is exercised (capture=...), so a leak would put bytes on obs
        return run(be, st=st, pol=pol or policy(), capture=self.capture)

    def assertNoTeams(self, text):
        for needle in ("Teams", "teams", "Microsoft", "Chat |"):
            self.assertNotIn(needle, text)

    def test_full_resolution_capture_goes_to_local_backends_only(self):
        for cls, want in ((self.Cloud, False), (self.Local, True)):
            be = cls()
            be.needs_screenshot = True
            pol = policy()
            pol["computer"]["allow_cloud_screenshots"] = True
            res, _h, _a = self.go(be, self.scene(self.win("0x1", "foot", "terminal")), pol)
            self.assertEqual(res["status"], "done", res)
            self.assertTrue(be.images[0])
            self.assertEqual(be.paths, [want])

    def test_teams_webapp_focused_blocks_image_and_text(self):
        be = self.Cloud()
        st = self.scene(self.win("0x1", "chrome-teams.microsoft.com__-Default", "Chat | Microsoft Teams"))
        res, hud, _ = self.go(be, st)
        self.assertEqual(res["status"], "done", res)
        self.assertEqual(be.images, [""])
        self.assertEqual(self.captures, 0)
        self.assertNoTeams(be.texts[0].replace("blocked sensitive app visible: Microsoft Teams", ""))
        self.assertIn("blocked sensitive app visible: Microsoft Teams", be.texts[0])
        self.assertNotIn("Search", be.texts[0])          # the Teams window's elements are withheld
        self.assertTrue(any("Cloud screenshot blocked (Microsoft Teams visible) — using text only"
                            in str(u.get("caption", "")) for u in hud.updates), hud.updates)

    def test_teams_for_linux_and_title_only_are_blocked(self):
        for cls, title in (("teams-for-linux", "Calendar"), ("firefox", "Chat | Microsoft Teams"),
                           ("Microsoft Teams - Preview", ""), ("ms-teams", "x")):
            with self.subTest(cls=cls, title=title):
                be = self.Cloud()
                res, _h, _a = self.go(be, self.scene(self.win("0x1", cls, title)))
                self.assertEqual(res["status"], "done", res)
                self.assertEqual((be.images, self.captures), ([""], 0))
                self.assertEqual(be.blocked, [["Microsoft Teams"]])
                self.assertNotIn("Chat |", be.texts[0])
                self.assertNotIn("teams-for-linux", be.texts[0])

    def test_teams_visible_in_another_tiled_window_blocks_the_picture(self):
        be = self.Cloud()
        st = self.scene(self.win("0x1", "foot", "terminal"),
                        self.win("0x2", "chrome-teams.microsoft.com__-Default", "Chat | Microsoft Teams"))
        res, _h, _a = self.go(be, st)
        self.assertEqual(res["status"], "done", res)
        self.assertEqual((be.images, self.captures), ([""], 0))
        self.assertEqual(be.blocked, [["Microsoft Teams"]])
        self.assertNoTeams(be.texts[0].replace("blocked sensitive app visible: Microsoft Teams", ""))
        self.assertIn("foot", be.texts[0])                 # the safe window is still described
        self.assertIn("Search", be.texts[0])               # and its elements are kept: the task continues

    def test_teams_on_another_workspace_does_not_block(self):
        be = self.Cloud()
        st = self.scene(self.win("0x1", "foot", "terminal"),
                        self.win("0x2", "teams-for-linux", "Chat | Microsoft Teams", ws="2"))
        res, _h, _a = self.go(be, st)
        self.assertEqual(res["status"], "done", res)
        self.assertTrue(be.images[0])                      # a normal screenshot goes out
        self.assertEqual((self.captures, be.blocked), (1, [[]]))

    def test_other_workspace_normal_apps_still_get_screenshots(self):
        for cls in ("foot", "code", "firefox"):
            with self.subTest(cls=cls):
                be = self.Cloud()
                self.captures = 0
                res, _h, _a = self.go(be, self.scene(self.win("0x1", cls, "work")))
                self.assertTrue(be.images[0], cls)
                self.assertEqual(self.captures, 1)

    def test_local_backend_still_sees_everything(self):
        be = self.Local()
        st = self.scene(self.win("0x1", "foot", "terminal"),
                        self.win("0x2", "teams-for-linux", "Chat | Microsoft Teams"))
        res, _h, _a = self.go(be, st)
        self.assertEqual(res["status"], "done", res)
        self.assertTrue(be.images[0])
        self.assertEqual(be.blocked, [[]])
        self.assertIn("teams-for-linux", be.texts[0])

    def test_password_chat_and_mail_apps_are_blocked_too(self):
        cases = {"org.keepassxc.KeePassXC": "KeePassXC", "Bitwarden": "Bitwarden", "1password": "1Password",
                 "proton-pass": "Proton Pass", "Slack": "Slack", "discord": "Discord", "whatsapp-for-linux": "WhatsApp",
                 "org.signal.Signal": "Signal", "org.telegram.desktop": "Telegram", "thunderbird": "Thunderbird",
                 "evolution": "Evolution", "chrome-outlook.office.com__-Default": "Mail",
                 "chrome-mail.google.com__-Default": "Mail", "pinentry-gtk-2": "Authentication prompt",
                 "hyprpolkitagent": "Authentication prompt", "hyprlock": "Lock screen"}
        for cls, label in cases.items():
            with self.subTest(cls=cls):
                be = self.Cloud()
                self.captures = 0
                res, _h, _a = self.go(be, self.scene(self.win("0x1", "foot", "t"), self.win("0x2", cls, "secret inbox")))
                self.assertEqual((be.images, self.captures), ([""], 0), cls)
                self.assertEqual(be.blocked, [[label]])
                body = "\n".join(l for l in be.texts[0].splitlines() if not l.startswith("PRIVACY:"))
                self.assertNotIn("secret inbox", body)
                self.assertNotIn(cls, body)

    def test_extra_apps_from_org_policy_and_user_prefs(self):
        be = self.Cloud()
        pol = policy()
        pol["computer"]["cloud_screenshot_block_apps"] = ["acme-vault"]
        res, _h, _a = self.go(be, self.scene(self.win("0x1", "foot", "t"), self.win("0x2", "acme-vault", "Keys")), pol)
        self.assertEqual((be.images, self.captures), ([""], 0))
        from computer import cloud_guard
        be2 = self.Cloud()
        with unittest.mock.patch.object(cloud_guard, "load_prefs", return_value={"cloud_screenshot_block_apps": ["Internal Wiki"]}):
            self.go(be2, self.scene(self.win("0x1", "foot", "t"), self.win("0x2", "firefox", "Internal Wiki - home")))
        self.assertEqual(be2.images, [""])

    def test_native_cloud_backend_never_gets_a_request_with_teams_visible(self):
        def no_net(*_a, **_k):
            raise AssertionError("a request must not be sent while Teams is visible")
        be = P.AnthropicComputerUse(transport=no_net, key_lookup=keys)
        st = self.scene(self.win("0x1", "foot", "t"), self.win("0x2", "teams-for-linux", "Chat | Microsoft Teams"))
        res, _h, act = self.go(be, st)
        self.assertEqual(res["status"], "needs_user", res)
        self.assertIn("Cloud screenshot blocked (Microsoft Teams visible)", res["summary"])
        self.assertEqual((act.calls, self.captures), ([], 0))

    def test_cloud_text_planner_gets_redacted_text(self):
        seen = []

        def complete(messages, system, schema):
            seen.append(messages[0]["content"])
            return json.dumps({"action": "done", "message": "ok", "element_id": "none"}), "fake"
        be = P.TextOnlyPlanner(route_provider="anthropic", complete=complete)
        st = self.scene(self.win("0x1", "chrome-teams.microsoft.com__-Default", "Chat | Microsoft Teams"))
        res, _h, _a = self.go(be, st)
        self.assertTrue(seen, res)
        self.assertNotIn("Chat |", seen[0])
        self.assertNotIn("chrome-teams", seen[0])
        self.assertIn("blocked sensitive app visible: Microsoft Teams", seen[0])

    def test_provider_layer_strips_image_even_if_loop_sent_one(self):
        be = self.Cloud()
        obs = P.Observation(a11y_text="x", screenshot_b64="AAAA",
                            active_window={"class": "teams-for-linux", "title": "t"})
        out = be.guard_observation(obs, policy())
        self.assertEqual(out.screenshot_b64, "")


class KeepFramesTests(unittest.TestCase):
    def test_frames_only_on_a_disposable_vm(self):
        for env, want in (({"OBUNTU_PILOT_KEEP_FRAMES": "1"}, False),
                          ({"OBUNTU_PILOT_KEEP_FRAMES": "1", "OBUNTU_DATAGEN_DISPOSABLE": "1"}, True),
                          ({"OBUNTU_DATAGEN_DISPOSABLE": "1"}, False)):
            with unittest.mock.patch.dict(os.environ, env, clear=False):
                for k in ("OBUNTU_PILOT_KEEP_FRAMES", "OBUNTU_DATAGEN_DISPOSABLE"):
                    if k not in env:
                        os.environ.pop(k, None)
                rec = Recorder({"content": [tool("t1", "left_click", {"coordinate": [250, 115]})], "stop_reason": "tool_use"}, END)
                res, _hud, _act = run(P.AnthropicComputerUse(transport=rec, key_lookup=keys))
                d = PL.TASKS_DIR / res["task_id"]
                self.assertEqual((d / "f001.txt").is_file(), want, env)
                if want:
                    self.assertIn("<screen", (d / "f001.txt").read_text())

    def test_frame_keeps_full_size_picture(self):
        try:
            from PIL import Image  # type: ignore
        except ImportError:
            self.skipTest("no PIL")
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_PILOT_KEEP_FRAMES": "1", "OBUNTU_DATAGEN_DISPOSABLE": "1"}):
            t = PL.TaskRecorder("g", backend={})
        src = t.dir / "shot.png"
        Image.new("RGB", (1280, 800), "white").save(src)
        t.frame(3, str(src), "<screen>x</screen>")
        with Image.open(t.dir / "f003.jpg") as im:
            self.assertEqual(im.size, (1280, 800))
        self.assertEqual((t.dir / "f003.txt").read_text(), "<screen>x</screen>")


class ScrollPosTests(unittest.TestCase):
    def _tiled_state(self):
        left = {"address": "0x1", "class": "thunar", "workspace": "1", "x": 10, "y": 34, "w": 944, "h": 988}
        right = {"address": "0x2", "class": "brave-browser", "workspace": "1", "x": 966, "y": 34, "w": 944, "h": 988}
        return PL.ScreenState(timestamp=0.0, monitors=[], windows=[left, right], active_window=right,
                              cursor=(0, 0), elements=[], tiers_used=[])

    def test_scroll_in_gap_between_tiled_windows_moves_into_active_window(self):
        st = self._tiled_state()
        self.assertEqual(PL._scroll_pos(P.PilotAction(kind="scroll", x=960, y=660), st), (1438, 528))

    def test_scroll_without_coords_uses_active_window_centre(self):
        st = self._tiled_state()
        self.assertEqual(PL._scroll_pos(P.PilotAction(kind="scroll"), st), (1438, 528))

    def test_scroll_inside_any_window_keeps_its_point(self):
        st = self._tiled_state()
        self.assertEqual(PL._scroll_pos(P.PilotAction(kind="scroll", x=300, y=400), st), (300, 400))
        self.assertEqual(PL._scroll_pos(P.PilotAction(kind="scroll", x=1200, y=400), st), (1200, 400))


if __name__ == "__main__":
    unittest.main(verbosity=1)
