#!/usr/bin/env python3
"""Offline tests for ai.cascade (the decision model + LLM cascade): no model, no network."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import os
import pathlib
import sys
import tempfile
import unittest
import unittest.mock

_TMP = tempfile.mkdtemp(prefix="obuntu-cascade-tests-")
os.environ.update(HOME=_TMP, XDG_STATE_HOME=f"{_TMP}/state", XDG_CONFIG_HOME=f"{_TMP}/config")
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from ai import cascade as C  # noqa: E402
from voice import s1  # noqa: E402

VOL = {"id": "os.volume_step", "source": "voice", "label": "Volume up or down", "safety": "safe",
       "argv": ["wpctl", "set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", "10%{sign}"],
       "slots": {"dir": {"type": "string", "enum": ["up", "down"]}}}
INSTALL = {"id": "menu.install.x", "source": "menu", "label": "Install X", "safety": "confirm",
           "argv": ["obuntu-install-item", "x"], "slots": {}}
ACTIONS = {"os.volume_step": VOL, "menu.install.x": INSTALL}


def pred(route="act", rp=0.99, intent="os.volume_step", ip=0.9, perception="none", pp=0.99, alts=()):
    return {"route": {"label": route, "p": rp}, "perception": {"label": perception, "p": pp},
            "intent": {"label": intent, "p": ip}, "alternatives": [{"label": a, "p": p} for a, p in alts]}


def which_all(_n):
    return "/bin/true"


class DecisionTests(unittest.TestCase):
    def setUp(self):
        self.cfg = dict(C.DEFAULTS)
        p = unittest.mock.patch.object(s1.shutil, "which", which_all)
        p.start()
        self.addCleanup(p.stop)

    def test_confident_safe_one_step_acts_alone(self):
        d = C.from_prediction(pred(), "turn the volume up", ACTIONS, self.cfg)
        self.assertEqual(d.mode, "act")
        self.assertEqual(d.quick["argv"][-1], "10%+")

    def test_threshold_is_configurable(self):
        d = C.from_prediction(pred(ip=0.6), "turn the volume up", ACTIONS, dict(self.cfg, act_min_p=0.7))
        self.assertEqual(d.mode, "hand_off")
        d = C.from_prediction(pred(ip=0.6), "turn the volume up", ACTIONS, dict(self.cfg, act_min_p=0.5))
        self.assertEqual(d.mode, "act")

    def test_route_head_must_agree(self):
        d = C.from_prediction(pred(rp=0.4), "turn the volume up", ACTIONS, self.cfg)
        self.assertEqual(d.mode, "hand_off")
        d = C.from_prediction(pred(route="pilot"), "turn the volume up", ACTIONS, self.cfg)
        self.assertEqual(d.mode, "hand_off")

    def test_multistep_and_unsafe_and_unknown_slots_go_to_the_llm(self):
        self.assertEqual(C.from_prediction(pred(), "turn the volume up and open firefox", ACTIONS, self.cfg).mode, "hand_off")
        self.assertEqual(C.from_prediction(pred(intent="menu.install.x"), "install x", ACTIONS, self.cfg).mode, "hand_off")
        self.assertEqual(C.from_prediction(pred(), "make some noise", ACTIONS, self.cfg).mode, "hand_off")

    def test_hint_carries_route_perception_and_top_guesses(self):
        d = C.from_prediction(pred(route="pilot", rp=0.97, perception="vision", pp=0.95, intent="os.volume_step", ip=0.62,
                                   alts=[("menu.install.x", 0.2), ("none", 0.05)]), "do the thing on screen", ACTIONS, self.cfg)
        self.assertEqual(d.mode, "hand_off")
        self.assertIn("several steps", d.hint)
        self.assertIn("screenshot", d.hint)
        self.assertIn("Volume up or down (62%)", d.hint)
        self.assertIn("Install X (20%)", d.hint)
        self.assertNotIn("none", d.hint)
        self.assertLess(len(d.hint), 400)

    def test_weak_guesses_are_left_out_and_empty_hint_is_empty(self):
        d = C.from_prediction(pred(route="escalate", rp=0.3, intent="os.volume_step", ip=0.05, perception="atspi", pp=0.3),
                              "write me a poem", ACTIONS, self.cfg)
        self.assertEqual((d.mode, d.candidates, d.hint), ("hand_off", [], ""))

    def test_text_only_look_when_s1_is_sure(self):
        d = C.from_prediction(pred(route="pilot", perception="atspi", pp=0.95, intent="none", ip=0.9), "go to settings and x", ACTIONS, self.cfg)
        self.assertTrue(d.skip_image)
        d = C.from_prediction(pred(route="pilot", perception="vision", pp=0.95, intent="none"), "x", ACTIONS, self.cfg)
        self.assertFalse(d.skip_image)
        d = C.from_prediction(pred(route="pilot", perception="atspi", pp=0.6, intent="none"), "x", ACTIONS, self.cfg)
        self.assertFalse(d.skip_image)

    def test_off_switch_and_no_prediction(self):
        self.assertEqual(C.from_prediction(pred(), "turn the volume up", ACTIONS, dict(self.cfg, enabled=False)).mode, "none")
        self.assertEqual(C.from_prediction(None, "x", ACTIONS, self.cfg).mode, "none")


class ConfigTests(unittest.TestCase):
    def setUp(self):
        C._cache = (0.0, {})
        self.addCleanup(lambda: setattr(C, "_cache", (0.0, {})))

    def test_user_file_overrides_and_is_clamped(self):
        up = C._user_path()
        up.parent.mkdir(parents=True, exist_ok=True)
        up.write_text(json.dumps({"act_min_p": 3, "hint_max": 99, "enabled": False, "bogus": 1, "hint_min_p": "x"}))
        try:
            cfg = C.config()
            self.assertEqual(cfg["act_min_p"], 1.0)
            self.assertEqual(cfg["hint_max"], 10)
            self.assertFalse(cfg["enabled"])
            self.assertEqual(cfg["hint_min_p"], C.config()["hint_min_p"])
            self.assertNotIn("bogus", cfg)
        finally:
            up.unlink()

    def test_broken_file_is_ignored(self):
        up = C._user_path()
        up.parent.mkdir(parents=True, exist_ok=True)
        up.write_text("{nope")
        try:
            self.assertIn("act_min_p", C.config())
        finally:
            up.unlink()

    def test_packaged_calibration_is_valid(self):
        p = C._packaged_path()
        self.assertTrue(p.is_file(), p)
        d = json.loads(p.read_text())
        self.assertTrue(0.3 <= d["act_min_p"] <= 1.0)
        self.assertEqual(C._clean(d)["act_min_p"], d["act_min_p"])


class LiveTests(unittest.TestCase):
    def test_no_model_means_old_behaviour(self):
        with unittest.mock.patch.object(s1, "shared", lambda: None):
            self.assertEqual(C.decide("turn the volume up", count=False).mode, "none")
            self.assertEqual(C.hint_for("turn the volume up"), "")

    def test_a_crashing_model_is_harmless(self):
        class Boom:
            actions = {}

            def predict(self, _t):
                raise RuntimeError("x")
        with unittest.mock.patch.object(s1, "shared", lambda: Boom()):
            self.assertEqual(C.decide("hello", count=False).mode, "none")

    def test_hint_for_only_when_handed_off(self):
        class M:
            actions = ACTIONS

            def __init__(self, p):
                self.p = p

            def predict(self, _t):
                return self.p
        with unittest.mock.patch.object(s1.shutil, "which", which_all):
            with unittest.mock.patch.object(s1, "shared", lambda: M(pred())):
                self.assertEqual(C.hint_for("turn the volume up"), "")           # handled alone: no LLM, no hint
            with unittest.mock.patch.object(s1, "shared", lambda: M(pred(route="pilot", rp=0.9, intent="none", ip=0.5))):
                self.assertIn("several steps", C.hint_for("do a thing on screen"))

    def test_counters(self):
        C.record("act")
        C.record("act")
        C.record("hand_off", skip_image=True)
        st = C.stats()
        self.assertEqual((st["act"], st["hand_off"], st["screenshots_skippable"]), (2, 1, 1))
        self.assertEqual(st["llm_prompt_tokens_saved"], 2 * C.LLM_PROMPT_TOKENS)


if __name__ == "__main__":
    unittest.main()
