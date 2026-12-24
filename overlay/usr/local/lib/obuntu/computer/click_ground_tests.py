#!/usr/bin/env python3
"""Offline tests for click grounding (computer.click_ground) and the post-click check in the Pilot loop.

Run:  python3 /usr/local/lib/obuntu/computer/click_ground_tests.py
Synthetic screen states and a fake actuator: no screen capture, no input, no network.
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
import time
import unittest
import unittest.mock

_TMP = tempfile.mkdtemp(prefix="obuntu-click-ground-tests-")
atexit.register(shutil.rmtree, _TMP, True)
os.environ.update(HOME=_TMP, XDG_STATE_HOME=f"{_TMP}/state", XDG_CACHE_HOME=f"{_TMP}/cache",
                  XDG_CONFIG_HOME=f"{_TMP}/config", XDG_RUNTIME_DIR=f"{_TMP}/run")
os.environ.pop("HYPRLAND_INSTANCE_SIGNATURE", None)
os.environ.pop("WAYLAND_DISPLAY", None)
os.environ.pop("OBUNTU_PILOT_GROUND", None)
pathlib.Path(f"{_TMP}/run").mkdir(parents=True)
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from computer import PAUSE_FLAG_PATH, Rect, ScreenState, UIElement  # noqa: E402
from computer import click_ground as CG  # noqa: E402
from computer import pilot_loop as PL  # noqa: E402
from computer import providers as P  # noqa: E402
from computer.safety import HumanOverrideMonitor  # noqa: E402


def el(i, name, x, y, w=30, h=30, role="button", source="atspi", **kw):
    return UIElement(id=i, role=role, name=name, rect=Rect(x, y, w, h), source=source, **kw)


def screen(els, win_class="org.gnome.TextEditor"):
    win = {"address": "0x1", "class": win_class, "title": "Note", "pid": 1, "workspace": "1",
           "x": 0, "y": 0, "w": 1920, "h": 1080}
    return ScreenState(timestamp=time.time(),
                       monitors=[{"name": "eDP-1", "x": 0, "y": 0, "w": 1920, "h": 1080, "scale": 1.0, "focused": True}],
                       windows=[dict(win, focused=True)], active_window=win, cursor=(5, 5), elements=els,
                       tiers_used=["hyprland", "atspi"])


TOOLBAR = [el("b1", "Bold", 500, 100), el("b2", "Italic", 540, 100), el("b3", "Underline", 580, 100),
           el("p1", "panel", 0, 0, 1920, 1080, role="panel")]


class GroundTests(unittest.TestCase):
    def test_point_inside_a_tree_element_clicks_its_exact_box(self):
        g = CG.ground(screen(TOOLBAR), 503, 127, mode_="a11y")
        self.assertEqual((g.how, g.el.id, g.x, g.y), ("tree_hit", "b1", 515, 115))

    def test_point_just_outside_snaps_to_the_nearest_element(self):
        g = CG.ground(screen(TOOLBAR), 515, 136, mode_="snap")          # 7 px under Bold
        self.assertEqual((g.how, g.el.id, (g.x, g.y)), ("snap", "b1", (515, 115)))
        self.assertAlmostEqual(g.nearest_px, 7.0)

    def test_a11y_mode_does_not_snap_and_off_mode_never_moves(self):
        self.assertEqual(CG.ground(screen(TOOLBAR), 515, 136, mode_="a11y").how, "raw")
        g = CG.ground(screen(TOOLBAR), 503, 127, mode_="off")
        self.assertEqual((g.how, g.x, g.y, g.hit.id), ("raw", 503, 127, "b1"))   # still logged

    def test_too_far_stays_raw(self):
        g = CG.ground(screen(TOOLBAR), 515, 300, mode_="snap")
        self.assertEqual((g.how, g.el), ("raw", None))
        self.assertGreater(g.nearest_px, CG.DEFAULT_SNAP_PX)

    def test_containers_and_huge_boxes_are_never_targets(self):
        g = CG.ground(screen(TOOLBAR), 1200, 700, mode_="snap")
        self.assertEqual(g.how, "raw")                                   # inside the panel only
        big = el("x", "Canvas", 0, 0, 1900, 1000, role="drawing area")
        self.assertFalse(CG.target_ok(big, Rect(0, 0, 1920, 1080)))

    def test_password_fields_are_never_snapped_onto(self):
        pw = el("pw", "Password", 500, 200, 200, 30, role="password", editable=True, sensitive=True)
        self.assertEqual(CG.ground(screen([pw]), 600, 238, mode_="snap").how, "raw")

    def test_vision_boxes_snap_only_when_asked(self):
        d = [el("d1", "Play", 900, 500, 24, 24, role="push button", source="detector")]
        self.assertEqual(CG.ground(screen(d, win_class="godot"), 930, 512, mode_="snap").how, "raw")  # default: tree only
        os.environ["OBUNTU_PILOT_SNAP_VISION"] = "1"
        self.addCleanup(os.environ.pop, "OBUNTU_PILOT_SNAP_VISION", None)
        g = CG.ground(screen(d, win_class="godot"), 930, 512, mode_="snap")
        self.assertEqual((g.how, g.el.id, g.x, g.y), ("snap", "d1", 912, 512))
        self.assertEqual(g.app, "pixel")

    def test_typing_click_prefers_an_editable_field(self):
        f = el("e1", "Search", 100, 100, 300, 30, role="textbox", editable=True)
        b = el("b9", "Go", 404, 100, 30, 30)
        g = CG.ground(screen([f, b]), 402, 115, mode_="snap", editable=True)
        self.assertEqual(g.el.id, "e1")

    def test_app_kind(self):
        self.assertEqual(CG.app_kind(screen(TOOLBAR)), "toolkit")
        self.assertEqual(CG.app_kind(screen(TOOLBAR[:3], win_class="firefox")), "browser")
        self.assertEqual(CG.app_kind(screen([], win_class="firefox")), "pixel")

    def test_retry_target_is_the_same_control_by_mouse_or_a_named_neighbour(self):
        g = CG.ground(screen(TOOLBAR), 503, 127, mode_="retry")
        e, pt, how = CG.retry_target(g, "Make it bold", "AT-SPI click on Bold [b1]")
        self.assertEqual((e.id, pt, how), ("b1", (515, 115), "pointer"))
        self.assertIsNone(CG.retry_target(g, "Make it bold", "clicked (515, 115) [left]"))  # already the mouse, named
        e, _pt, how = CG.retry_target(g, "Clicking Italic", "clicked (515, 115) [left]")
        self.assertEqual((e.id, how), ("b2", "named"))
        self.assertIsNone(CG.retry_target(g, "Clicking", "clicked (515, 115) [left]"))  # never just the next box

    def test_outcome(self):
        self.assertEqual(CG.outcome({"effect": "no_effect", "confidence": 0.8}, False, False), ("no_effect", "no_change"))
        self.assertEqual(CG.outcome({"effect": "no_effect", "confidence": 0.5}, True, False), ("worked", ""))
        self.assertEqual(CG.outcome({"effect": "no_effect", "confidence": 0.5}, None, None), ("unknown", "cannot_tell"))
        self.assertEqual(CG.outcome({"effect": "worked", "not_progress": 0.9}, None, None), ("worked", "wrong_effect"))
        self.assertEqual(CG.outcome({"effect": "error"}, None, None), ("error", "actuator"))
        # element-list-only change, pixels still: not a press (logged "worked" before, on clicks that hit empty space)
        tree_only = {"effect": "worked", "confidence": 0.8, "signals": {"elements_added": 1, "screen_changed": True}}
        self.assertEqual(CG.outcome(tree_only, False, False), ("no_effect", "no_change"))
        self.assertEqual(CG.outcome(tree_only, None, None), ("worked", ""))          # no pixel evidence: trust it
        self.assertEqual(CG.outcome(dict(tree_only, signals={"title_changed": True}), False, False), ("worked", ""))

    def test_region_change(self):
        a = [10] * 256
        self.assertFalse(CG.region_changed(a, [11] * 256))
        self.assertTrue(CG.region_changed(a, [10] * 200 + [200] * 56))
        self.assertIsNone(CG.region_changed(a, None))

    def test_mode_from_env_and_policy(self):
        os.environ["OBUNTU_PILOT_GROUND"] = "snap"
        self.addCleanup(os.environ.pop, "OBUNTU_PILOT_GROUND", None)
        self.assertEqual(CG.mode({"computer": {"ground_mode": "off"}}), "snap")
        os.environ["OBUNTU_PILOT_GROUND"] = "bogus"
        self.assertEqual(CG.mode({"computer": {"ground_mode": "off"}}), "off")
        self.assertEqual(CG.mode({}), CG.DEFAULT_MODE)


# ------------------------------------------------------------------ the loop: grounding, check, one retry

class FakeHud:
    def __init__(self):
        self.extra, self.updates = {}, []

    def update(self, **kw):
        self.updates.append(kw)

    def hide_for_capture(self, hide):
        pass

    def flash_and_clear(self, status, caption, hold_s=0):
        pass

    def request_confirmation(self, summary, reason, target_rect=None, timeout_s=40):
        return "deny"


class FakeActuator:
    def __init__(self, invoke_msg="AT-SPI click on X [b1]"):
        self.calls, self.invoke_msg = [], invoke_msg

    def click_element(self, x, y, **kw):
        self.calls.append(("click_element", x, y, kw.get("el").id if kw.get("el") else ""))
        return True, self.invoke_msg

    def __getattr__(self, name):
        def f(*a, **kw):
            self.calls.append((name,) + tuple(a[:2]))
            return True, f"clicked ({a[0]}, {a[1]}) [left]" if name == "click" else f"{name} ok"
        return f


def tool(i, action, extra=None):
    return {"type": "tool_use", "id": i, "name": "computer", "input": {"action": action, **(extra or {})}}


END = {"content": [{"type": "text", "text": "Done."}], "stop_reason": "end_turn"}


class Recorder:
    def __init__(self, *responses):
        self.responses, self.calls = list(responses), []

    def __call__(self, url, payload, headers, timeout):
        self.calls.append(payload)
        return self.responses.pop(0) if self.responses else END


def run_loop(st, responses, mode, actuator=None, confirm=True):
    os.environ["OBUNTU_PILOT_GROUND"] = mode
    PAUSE_FLAG_PATH.unlink(missing_ok=True)
    rec = Recorder(*responses)
    be = P.AnthropicComputerUse(transport=rec, key_lookup=lambda _p: "k")
    act = actuator or FakeActuator()
    pol = {"ai": {"mode": "hybrid", "allow_cloud_providers": True, "allow_subscriptions": True,
                  "approved_cloud_providers": [], "redact_pii": False}, "computer": {"allow_cloud_screenshots": True}}
    res = PL.run_native_task("format the note", be, "", hud=FakeHud(),
                             monitor=HumanOverrideMonitor(enable_mouse_takeover=False, pause_on_takeover=True),
                             actuator=act, policy=pol, steps_limit=4, confirm_enabled=confirm,
                             observe_override=lambda **_k: st, sleep=lambda s: None)
    log = PL.TASKS_DIR / res["task_id"] / "clicks.jsonl"
    rows = [json.loads(x) for x in log.read_text().splitlines()] if log.exists() else []
    return res, act, rows


class LoopTests(unittest.TestCase):
    def tearDown(self):
        os.environ.pop("OBUNTU_PILOT_GROUND", None)

    def test_off_mode_clicks_the_raw_point_and_logs_what_it_hit(self):
        res, act, rows = run_loop(screen(TOOLBAR), [{"content": [tool("t1", "left_click", {"coordinate": [503, 127]})],
                                                     "stop_reason": "tool_use"}, END], "off")
        self.assertEqual(act.calls[0], ("click", 503, 127))
        self.assertEqual((rows[0]["how"], rows[0]["hit"]["id"], rows[0]["mode"]), ("raw", "b1", "off"))
        self.assertEqual(rows[1]["check"], "no_effect")   # the fake screen never changes
        self.assertEqual(len([c for c in act.calls if c[0] in ("click", "click_element")]), 1, "off never retries")

    def test_every_model_turn_logs_where_its_time_went(self):
        res, _act, _rows = run_loop(screen(TOOLBAR), [{"content": [tool("t1", "left_click", {"coordinate": [503, 127]})],
                                                      "stop_reason": "tool_use"}, END], "off")
        rows = [json.loads(x) for x in (PL.TASKS_DIR / res["task_id"] / "timing.jsonl").read_text().splitlines()]
        self.assertGreaterEqual(len(rows), 1)
        self.assertEqual(rows[0]["actions"], 1)
        for k in ("observe_ms", "think_ms", "act_ms"):
            self.assertGreaterEqual(rows[0][k], 0)

    def test_type_with_no_position_focuses_the_named_field_first(self):
        chat = [el("l1", "Ravi", 576, 548, 33, 18, role="link", clickable=True),
                el("m1", "Message Ravi", 600, 650, 400, 30, role="entry", editable=True)]
        typing = [{"content": [tool("t1", "type", {"text": "see you Monday"})], "stop_reason": "tool_use"}, END]
        _res, act, _rows = run_loop(screen(chat, "brave-browser"), typing, "a11y")
        self.assertEqual(act.calls[0], ("click_element", 800, 665, "m1"))
        self.assertEqual(act.calls[1][0], "type_text")
        _res, act, _rows = run_loop(screen(chat, "brave-browser"), typing, "off")
        self.assertEqual(act.calls[0][0], "type_text", "off mode types where the focus already is")

    def test_type_focus_is_only_used_when_unambiguous(self):
        two = [el("a", "First name", 0, 0, 200, 30, role="entry", editable=True),
               el("b", "Last name", 0, 40, 200, 30, role="entry", editable=True)]
        self.assertIsNone(CG.type_focus_target(screen(two), "Typing Alice"))
        self.assertEqual(CG.type_focus_target(screen(two), "Typing last name").id, "b")
        focused = [dict_el for dict_el in two]
        focused[0].focused = True
        self.assertEqual(CG.type_focus_target(screen(focused), "Typing last name").id, "b")   # names the other field
        self.assertIsNone(CG.type_focus_target(screen(focused), "Typing first name"))
        pw = [el("p", "Password", 0, 0, 200, 30, role="password text", editable=True, sensitive=True)]
        self.assertIsNone(CG.type_focus_target(screen(pw), "Typing password"))
        self.assertEqual(CG.type_focus_target(screen([two[1].__class__(**{**two[1].__dict__, "focused": False})]),
                                              "Typing Alice").id, "b")   # the only field

    @staticmethod
    def _page(*fields, focused="document"):
        bar = el("e1", "Address and search bar", 400, 40, 900, 30, role="textbox", editable=True)
        doc = el("e2", "Calendar", 10, 110, 1900, 900, role="document web")
        doc.focused = focused == "document"
        return [bar, doc, *fields]

    def test_type_focus_ignores_the_browsers_own_bar(self):
        msg = el("m1", "Message Nina", 600, 650, 400, 30, role="textbox", editable=True)
        st = screen(self._page(msg), "brave-browser")
        self.assertEqual(CG.type_focus_target(st, "Typing message").id, "m1")
        self.assertEqual(CG.type_focus_target(st, "Typing REF107484", "REF107484").id, "m1")   # the page's only field
        self.assertEqual(CG.type_focus_target(st, "Typing the address", "example.com/page").id, "e1")

    def test_type_moves_to_the_field_the_model_names(self):
        t = el("t", "Title", 600, 500, 300, 30, role="textbox", editable=True)
        t.focused = True
        parts = [el(f"d{i}", f"{n} Date", 600 + i * 30, 540, 28, 24, role="number", editable=True)
                 for i, n in enumerate(("Month", "Day", "Year"))]
        loc = el("l", "Location", 600, 600, 300, 30, role="textbox", editable=True)
        st = screen(self._page(t, *parts, loc, focused=""), "brave-browser")
        self.assertEqual(CG.type_focus_target(st, "Typing 01/18/2027 into Date", "01/18/2027").id, "d0")
        self.assertEqual(CG.type_focus_target(st, "Typing into Location", "Oskel library").id, "l")
        self.assertIsNone(CG.type_focus_target(st, "Typing Haircut into Title", "Haircut"))   # already there
        self.assertIsNone(CG.type_focus_target(st, "Typing Haircut", "Haircut"))              # names none: stay
        t.focused, parts[1].focused = False, True
        self.assertIsNone(CG.type_focus_target(st, "Typing 18 into Date", "18"))              # a part of Date has it

    def test_asked_again_takes_the_first_empty_field_but_never_submits_a_guess(self):
        f = [el("t", "Title", 600, 500, 300, 30, role="textbox", editable=True),
             el("l", "Location", 600, 600, 300, 30, role="textbox", editable=True)]
        f[0].value = "x"
        st = screen(self._page(*f), "brave-browser")
        self.assertIsNone(CG.type_focus_target(st, "Typing Dentist", "Dentist"))
        self.assertEqual(CG.type_focus_target(st, "Typing Dentist", "Dentist", insist=True).id, "l")
        f[0].value = ""
        t = {"content": [tool("t1", "type", {"text": "Dentist"})], "stop_reason": "tool_use"}
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_PILOT_TYPE_FOCUS": "1"}):
            _res, act, _rows = run_loop(st, [t, t, END], "off")
        self.assertEqual([c[0] for c in act.calls][:2], ["click_element", "type_text"])
        self.assertEqual(act.calls[0][3], "t")

    def test_typing_into_nothing_is_reported_instead_of_done(self):
        f = [el("t", "Title", 600, 500, 300, 30, role="textbox", editable=True),
             el("l", "Location", 600, 600, 300, 30, role="textbox", editable=True)]
        typing = [{"content": [tool("t1", "type", {"text": "Dentist"})], "stop_reason": "tool_use"}, END]
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_PILOT_TYPE_FOCUS": "1"}):
            st = screen(self._page(*f), "brave-browser")
            res, act, _rows = run_loop(st, typing, "off")
            self.assertEqual([c for c in act.calls if c[0] == "type_text"], [])
            self.assertIn("'Title', 'Location'", CG.not_typed_note(st, "Dentist"))
            step = json.loads((PL.TASKS_DIR / res["task_id"] / "steps.jsonl").read_text().splitlines()[0])
            self.assertEqual((step["ok"], step["detail"]), (False, "not typed: no field has the keyboard"))
            f[0].focused = True     # a focused field: type as always
            _res, act, _rows = run_loop(screen(self._page(*f, focused="")), typing, "off")
            self.assertEqual(act.calls[0][0], "type_text")
        # not a web page (type to find in a list), and the switch off: type as always
        f[0].focused = False
        self.assertEqual(CG.not_typed_note(screen(f)), "")
        _res, act, _rows = run_loop(screen(self._page(*f), "brave-browser"), typing, "off")
        self.assertEqual(act.calls[0][0], "type_text")

    def test_snap_moves_a_near_miss_onto_the_element(self):
        res, act, rows = run_loop(screen(TOOLBAR), [{"content": [tool("t1", "left_click", {"coordinate": [515, 136]})],
                                                     "stop_reason": "tool_use"}, END], "snap")
        self.assertEqual(act.calls[0], ("click_element", 515, 115, "b1"))
        self.assertEqual((rows[0]["how"], rows[0]["to"]["id"]), ("snap", "b1"))

    def test_retry_once_with_the_mouse_after_an_invoke_that_changed_nothing(self):
        res, act, rows = run_loop(screen(TOOLBAR), [{"content": [tool("t1", "left_click", {"coordinate": [503, 127]})],
                                                     "stop_reason": "tool_use"}, END], "retry")
        clicks = [c for c in act.calls if c[0] in ("click", "click_element")]
        self.assertEqual(clicks, [("click_element", 515, 115, "b1"), ("click", 515, 115)])
        checks = [r for r in rows if "check" in r]
        self.assertEqual([c.get("retry_of") for c in checks], [None, rows[0]["n"]])
        self.assertTrue(any("changed nothing" in h for h in res["history"]))

    def test_never_retries_a_gated_click(self):
        send = [el("s1", "Send", 500, 100, 60, 30), el("s2", "Send now", 570, 100, 80, 30)]
        res, act, rows = run_loop(screen(send), [{"content": [tool("t1", "left_click", {"coordinate": [530, 115]})],
                                                  "stop_reason": "tool_use"}, END], "retry", confirm=False)
        clicks = [c for c in act.calls if c[0] in ("click", "click_element")]
        self.assertEqual(len(clicks), 1, f"a send is never clicked twice by Pilot itself (even with --no-confirm): {clicks}")
        self.assertTrue(rows[0]["gated"])

    def test_retry_prefers_strictly_better_name_match_over_partial_hit(self):
        menu = [el("m1", "Create Folder...", 100, 100, 160, 24, role="menuitem"),
                el("m2", "Create Document", 100, 126, 160, 24, role="menu")]
        g = CG.ground(screen(menu, "thunar"), 150, 137, mode_="retry")
        self.assertEqual(g.el.id, "m2")
        pick = CG.retry_target(g, "Clicking Create Folder...", "clicked (150, 137) [left]")
        self.assertIsNotNone(pick)
        self.assertEqual((pick[0].id, pick[2]), ("m1", "named"))
        # equal score (1 == 1) does not jump sideways
        self.assertIsNone(CG.retry_target(g, "Clicking Create", "clicked (150, 137) [left]"))

    def test_no_effect_click_in_file_manager_tells_model_to_double_click(self):
        from unittest import mock
        st = screen([], "thunar")
        g = CG.ground(st, 384, 156, mode_="off")
        act = P.PilotAction(kind="click", x=384, y=156, say="Clicking Desktop")
        cc = {"n": 3, "g": g, "act": act, "detail": "clicked (384, 156) [left]", "vd": {"effect": "worked", "signals": {}},
              "vnote": "", "before_region": [10] * 256, "before_dhash": "0" * 16, "retried": False, "gated": False}
        sess = type("S", (), {"history": []})()
        task = PL.TaskRecorder("g", backend={})
        geo = P.Geometry(0, 0, 1920, 1080)
        with mock.patch.object(CG, "region_signature", return_value=[10] * 256):
            ret = PL._check_click(cc, st, "/tmp/x.png", geo, "0" * 16, task, sess, [],
                                  ground_mode="off", step=3, stopped=False, run=lambda *_a: (None, False))
        self.assertIsNone(ret)
        self.assertEqual(len(sess.history), 1)
        self.assertIn("changed nothing", sess.history[0])
        self.assertIn("double-click", sess.history[0])

    def test_browser_and_editable_skip_pointer_retry_while_named_retry_stays(self):
        els = [el("b1", "Guess", 500, 100, 60, 30), el("b2", "Submit", 570, 100, 60, 30),
               el("f1", "Your guess", 400, 100, 90, 30, role="entry", editable=True)]
        gb = CG.ground(screen(els, "brave-browser"), 530, 115, mode_="retry")
        self.assertEqual(gb.app, "browser")
        self.assertIsNone(CG.retry_target(gb, "Clicking Guess", "AT-SPI(rust) press on Guess [b1]"))
        pick = CG.retry_target(gb, "Clicking Submit", "AT-SPI(rust) press on Guess [b1]")
        self.assertIsNotNone(pick)
        self.assertEqual((pick[0].id, pick[2]), ("b2", "named"))
        ge = CG.ground(screen(els, "thunar"), 440, 115, mode_="retry")
        self.assertIsNone(CG.retry_target(ge, "Clicking Your guess", "AT-SPI(rust) activate on Your guess [f1]"))

    def test_file_manager_no_effect_click_retries_as_double_click(self):
        from unittest import mock
        st = screen([], "thunar")
        g = CG.ground(st, 384, 156, mode_="retry")
        act = P.PilotAction(kind="click", x=384, y=156, say="Clicking Desktop")
        cc = {"n": 3, "g": g, "act": act, "detail": "clicked (384, 156) [left]", "vd": {"effect": "worked", "signals": {}},
              "vnote": "", "before_region": [10] * 256, "before_dhash": "0" * 16, "retried": False, "gated": False}
        sess = type("S", (), {"history": []})()
        task = PL.TaskRecorder("g", backend={})
        geo = P.Geometry(0, 0, 1920, 1080)
        ran = []
        def fake_run(ract, rclicks, gm):
            ran.append((ract.kind, ract.x, ract.y, gm))
            rclicks.append({"n": 4, "g": g, "act": ract, "ok": True, "detail": "clicked (384, 156) [left] x2"})
            return P.ActionOutcome("", ok=True, detail="clicked (384, 156) [left] x2"), False
        with mock.patch.object(CG, "region_signature", return_value=[10] * 256):
            ret = PL._check_click(cc, st, "/tmp/x.png", geo, "0" * 16, task, sess, [],
                                  ground_mode="retry", step=3, stopped=False, run=fake_run)
        self.assertIsNotNone(ret)
        self.assertEqual(ran, [("double_click", 384, 156, "off")])
        self.assertIn("double-click", sess.history[0])


if __name__ == "__main__":
    unittest.main(verbosity=1)
