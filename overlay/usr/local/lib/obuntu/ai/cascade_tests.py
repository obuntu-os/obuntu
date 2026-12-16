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
            with unittest.mock.patch.object(s1, "shared", lambda: M(pred(ip=0.97))):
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


CLOSE = {"id": "os.close_app", "source": "pilot", "label": "Close an app", "safety": "safe",
         "argv": ["hyprctl", "dispatch", "closewindow", "class:(?i){app}"], "slots": {"app": {"type": "string", "examples": ["firefox"]}}}
SHOT = {"id": "cli.obuntu-capture.region", "source": "cli", "label": "Screenshot a region", "safety": "safe",
        "argv": ["obuntu-capture", "region"], "slots": {}}


class RiskTierTests(unittest.TestCase):
    def test_tier_of_actions(self):
        self.assertEqual(C.risk_tier(VOL), "reversible")
        self.assertEqual(C.risk_tier(CLOSE), "destructive")
        self.assertEqual(C.risk_tier({"id": "cli.obuntu-recovery.os-rollback", "argv": ["obuntu-recovery", "rollback"]}), "destructive")
        self.assertEqual(C.risk_tier({"id": "menu.system.sys_lock", "argv": ["loginctl", "lock-session"]}), "destructive")
        self.assertEqual(C.risk_tier({"id": "x.y", "argv": ["hyprctl", "dispatch", "killactive"]}), "destructive")
        self.assertEqual(C.risk_tier(SHOT), "screen")
        self.assertEqual(C.risk_tier({"id": "menu.trigger.clipboard", "argv": ["x"]}), "screen")
        self.assertEqual(C.risk_tier({"id": "cli.obuntu-skills.show", "argv": ["obuntu-skills", "show"]}), "reversible")  # "skills" is not "kill"
        self.assertEqual(C.risk_tier({"id": "os.open_app", "argv": ["obuntu-computer", "open-app", "x"]}), "reversible")
        self.assertEqual(C.risk_tier(None), "reversible")

    def test_thresholds_never_looser_than_reversible(self):
        t = C.tier_thresholds({**C.DEFAULTS, "act_min_p": 0.95, "act_min_p_destructive": 0.6, "act_min_p_screen": 0.6})
        self.assertEqual(t, {"reversible": 0.95, "destructive": 0.95, "screen": 0.95})
        t = C.tier_thresholds({**C.DEFAULTS, "act_min_p": 0.7})
        self.assertGreater(t["destructive"], t["screen"] - 1e-9)
        self.assertGreater(t["screen"], t["reversible"])

    def test_stricter_tier_needs_surer_model(self):
        cfg = {**C.DEFAULTS, "act_min_p": 0.7, "act_min_p_destructive": 0.95, "act_min_p_screen": 0.85}
        acts = {**ACTIONS, "os.close_app": CLOSE, "cli.obuntu-capture.region": SHOT}
        with unittest.mock.patch.object(s1.shutil, "which", which_all):
            # reversible at 0.8: acts; close at 0.8: does not; close at 0.97: acts; screenshot at 0.8: no, at 0.9: yes
            self.assertEqual(C.from_prediction(pred(ip=0.8), "turn the volume up", acts, cfg).mode, "act")
            self.assertEqual(C.from_prediction(pred(intent="os.close_app", ip=0.8), "close firefox", acts, cfg).mode, "hand_off")
            d = C.from_prediction(pred(intent="os.close_app", ip=0.97), "close firefox", acts, cfg)
            self.assertEqual((d.mode, d.quick["tier"]), ("act", "destructive"))
            self.assertEqual(C.from_prediction(pred(intent="cli.obuntu-capture.region", ip=0.8), "take a screenshot", acts, cfg).mode, "hand_off")
            self.assertEqual(C.from_prediction(pred(intent="cli.obuntu-capture.region", ip=0.9), "take a screenshot", acts, cfg).mode, "act")

    def test_packaged_calibration_is_tiered_and_ordered(self):
        raw = json.loads((pathlib.Path(C.__file__).resolve().parents[4] / "share/obuntu/ai/cascade.json").read_text())
        self.assertLessEqual(raw["act_min_p"], raw["act_min_p_screen"])
        self.assertLessEqual(raw["act_min_p_screen"], raw["act_min_p_destructive"])


class LexicalTrapTests(unittest.TestCase):
    TRAPS = ["don't turn the volume up", "do not close firefox", "never lock the screen", "how do I turn the volume up",
             "what does close firefox do", "he told me to mute the sound", "yesterday I had to turn the brightness down",
             "if I turn the volume up will it break", "what if you closed everything", "i read an article about how to turn on bluetooth"]
    COMMANDS = ["turn the volume up", "close firefox", "could you make it a bit brighter", "please lock the screen", "open the documentation",
                "switch to dark mode", "i want to turn the volume up", "can you turn bluetooth on", "show me the apps", "would you mute the sound"]

    def test_traps_are_caught(self):
        for t in self.TRAPS:
            self.assertTrue(C.trap_reason(t), t)

    def test_real_commands_pass(self):
        for t in self.COMMANDS:
            self.assertEqual(C.trap_reason(t), "", t)

    def test_trap_never_acts_and_tells_the_llm(self):
        with unittest.mock.patch.object(s1.shutil, "which", which_all):
            d = C.from_prediction(pred(ip=0.99), "don't turn the volume up", ACTIONS, dict(C.DEFAULTS))
            self.assertEqual(d.mode, "hand_off")
            self.assertIn("negation", d.hint)
            self.assertIsNone(s1.decide(pred(ip=0.99), ACTIONS, "how do i turn the volume up"))
            self.assertIsNotNone(s1.decide(pred(ip=0.99), ACTIONS, "turn the volume up"))


if __name__ == "__main__":
    unittest.main()
