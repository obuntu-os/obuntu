#!/usr/bin/env python3
"""Offline tests for voice.followup (multi-turn follow-ups of the fast command path)."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import pathlib
import sys
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from voice import followup as F  # noqa: E402

VOL = {"id": "os.volume_step", "label": "Volume up or down", "safety": "safe",
       "argv": ["wpctl", "set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", "10%{sign}"],
       "slots": {"dir": {"type": "string", "enum": ["up", "down"]}}}
MUTE = {"id": "os.mute", "label": "Mute", "safety": "safe", "argv": ["wpctl", "set-mute", "@DEFAULT_AUDIO_SINK@", "{v}"],
        "slots": {"state": {"type": "string", "enum": ["mute", "unmute"]}}}
CLOSE = {"id": "os.close_app", "label": "Close an app", "safety": "safe", "argv": ["hyprctl", "dispatch", "closewindow", "class:{app}"],
         "slots": {"app": {"type": "string"}}}
ACTS = {a["id"]: a for a in (VOL, MUTE, CLOSE)}


def prev(aid, slots, t=100.0):
    return {"action_id": aid, "slots": slots, "t": t}


class FollowUpTests(unittest.TestCase):
    def test_phrases(self):
        for t in ("again", "a bit more", "Once more, please.", "yes more", "keep going"):
            self.assertEqual(F.is_followup(t), "repeat", t)
        for t in ("undo that", "the other way", "a bit less", "That's too much!", "go back"):
            self.assertEqual(F.is_followup(t), "reverse", t)
        for t in ("more bluetooth", "undo my taxes", "do it again tomorrow please", "turn the volume up", "", "again and again tomorrow"):
            self.assertEqual(F.is_followup(t), "", t)

    def test_repeat_and_reverse_volume(self):
        q = F.resolve(prev("os.volume_step", {"dir": "up"}), "a bit more", ACTS, now=110.0)
        self.assertEqual(q["argv"][-1], "10%+")
        self.assertEqual(q["via"], "s1-followup")
        q = F.resolve(prev("os.volume_step", {"dir": "up"}), "undo that", ACTS, now=110.0)
        self.assertEqual(q["argv"][-1], "10%-")
        self.assertEqual(q["slots"], {"dir": "down"})

    def test_reverse_mute(self):
        q = F.resolve(prev("os.mute", {"state": "mute"}), "the other way", ACTS, now=110.0)
        self.assertEqual(q["argv"][-1], "0")

    def test_nothing_to_follow_or_stale(self):
        self.assertIsNone(F.resolve(None, "again", ACTS, now=110.0))
        self.assertIsNone(F.resolve(prev("os.volume_step", {"dir": "up"}), "again", ACTS, now=100.0 + F.WINDOW_S + 1))

    def test_never_repeats_risky_actions(self):
        self.assertIsNone(F.resolve(prev("os.close_app", {"app": "firefox"}), "again", ACTS, now=110.0))
        self.assertIsNone(F.resolve(prev("os.close_app", {"app": "firefox"}), "undo that", ACTS, now=110.0))

    def test_again_on_a_non_step_action_does_nothing(self):
        self.assertIsNone(F.resolve(prev("os.mute", {"state": "mute"}), "again", ACTS, now=110.0))


if __name__ == "__main__":
    unittest.main()
