"""Opt-in training recorder (computer/trainrec.py): off by default, Obuntu's own UI only, redacted.

    cd overlay/usr/local/lib/obuntu && python3 -m unittest -q computer.trainrec_tests
"""
from __future__ import annotations

import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json  # noqa: E402
import os  # noqa: E402
import unittest  # noqa: E402

from computer import Rect, UIElement, trainrec  # noqa: E402


def els():
    return [
        UIElement(id="u1", role="page tab", name="Models", rect=Rect(734, 304, 73, 30), source="obuntu-ui"),
        UIElement(id="u2", role="entry", name="Search models", rect=Rect(597, 346, 492, 16), source="obuntu-ui",
                  editable=True, value="qwen"),
        UIElement(id="u3", role="entry", name="API key", rect=Rect(597, 400, 300, 16), source="obuntu-ui",
                  editable=True, sensitive=True, value="sk-ant-api03-secretsecretsecret"),
        UIElement(id="u4", role="label", name="Signed in as owner@example.com", rect=Rect(597, 430, 300, 16),
                  source="obuntu-ui"),
        UIElement(id="e1", role="push button", name="Send to my bank adviser", rect=Rect(10, 10, 80, 30)),
        UIElement(id="t1", role="text", name="Dear Sam, my results", rect=Rect(10, 60, 300, 20), source="ocr"),
    ]


class TrainRecTests(unittest.TestCase):
    def setUp(self):
        trainrec.delete_all()
        trainrec.set_enabled(False)

    def test_off_by_default_records_nothing(self):
        cfg = trainrec._cfg_path()
        cfg.unlink(missing_ok=True)
        self.assertFalse(trainrec.enabled())
        r = trainrec.SessionRecorder("mcp")
        self.assertFalse(r.step(els(), {"type": "click"}, els()[0], True, "ok"))
        self.assertIsNone(r.finish())
        self.assertFalse(trainrec.episodes_path().exists())

    def test_only_actions_on_obuntu_ui_are_kept(self):
        trainrec.set_enabled(True)
        e = els()
        r = trainrec.SessionRecorder("pilot")
        self.assertTrue(r.step(e, {"type": "click"}, e[0], True, "clicked Models"))
        self.assertFalse(r.step(e, {"type": "click"}, e[4], True, "sent"))           # another app: dropped
        self.assertFalse(r.step(e, {"type": "type", "text": "hi"}, None, True, ""))  # no target: dropped
        self.assertTrue(r.step(e, {"type": "type", "text": "qwen for owner@example.com"}, e[1], True, "typed"))
        rec = r.finish()
        self.assertEqual(rec["schema"], "obuntu-gym-traj/1")                       # the Gym's schema
        self.assertEqual(rec["dataset_split"], "real-unverified")
        self.assertEqual(len(rec["steps"]), 2)
        blob = json.dumps(rec)
        for leak in ("bank adviser", "Dear Sam", "owner@example.com", "sk-ant-api03"):
            self.assertNotIn(leak, blob)                                            # other apps / PII / keys
        obs = rec["steps"][0]["obs"]
        self.assertEqual(obs["tiers"], ["obuntu-ui"])
        self.assertTrue(all(x["source"] == "obuntu-ui" for x in obs["elements"]))
        self.assertNotIn("value", next(x for x in obs["elements"] if x["name"] == "API key"))
        self.assertEqual(rec["goal"], "")                                           # the request's wording: never
        self.assertNotIn("windows", obs)
        self.assertNotIn("active", obs)
        self.assertEqual(rec["steps"][1]["action"]["target"]["name"], "Search models")
        st = trainrec.status()
        self.assertEqual((st["episodes"], st["steps"], st["uploaded"]), (1, 2, False))
        self.assertEqual(trainrec.episodes_path().stat().st_mode & 0o777, 0o600)

    def test_controls_showing_a_window_title_are_left_out(self):
        # Found in the test VM: the top bar shows the focused window's title.
        trainrec.set_enabled(True)
        e = els() + [UIElement(id="u9", role="label", name="Bank statement for demo account",
                               rect=Rect(150, 0, 300, 24), source="obuntu-ui")]
        titles = ["Bank statement for demo account"]
        r = trainrec.SessionRecorder("mcp")
        self.assertFalse(r.step(e, {"type": "click"}, e[-1], True, "", titles=titles))
        self.assertTrue(r.step(e, {"type": "click"}, e[0], True, "", titles=titles))
        self.assertNotIn("Bank statement", json.dumps(r.finish()))

    def test_text_typed_into_a_secret_field_is_never_kept(self):
        trainrec.set_enabled(True)
        e = els()
        r = trainrec.SessionRecorder("mcp")
        r.step(e, {"type": "type", "text": "hunter2"}, e[2], True, "typed")
        rec = r.finish()
        self.assertNotIn("hunter2", json.dumps(rec))
        self.assertNotIn("text", rec["steps"][0]["action"])

    def test_teams_chat_and_notifications_are_never_kept(self):
        trainrec.set_enabled(True)
        teams_notif = UIElement(id="u10", role="push button", name="Microsoft Teams: Q4 budget review with Alice",
                                rect=Rect(1400, 50, 320, 60), source="obuntu-ui")
        slack_notif = UIElement(id="u11", role="label", name="Slack: private incident update",
                                rect=Rect(1400, 120, 320, 40), source="obuntu-ui")
        notify_dict = {"id": "u12", "role": "label", "name": "New message", "source": "obuntu-ui",
                       "ns": "obuntu-notify", "rect": {"x": 1400, "y": 180, "w": 300, "h": 40}}
        pw_mgr = UIElement(id="u13", role="push button", name="Bitwarden vault",
                           rect=Rect(200, 900, 80, 40), source="obuntu-ui")
        e = els() + [teams_notif, slack_notif, notify_dict, pw_mgr]
        r = trainrec.SessionRecorder("mcp")
        self.assertFalse(r.step(e, {"type": "click"}, teams_notif, True, ""))
        self.assertFalse(r.step(e, {"type": "click"}, notify_dict, True, ""))
        self.assertFalse(r.step(e, {"type": "click"}, pw_mgr, True, ""))
        self.assertTrue(r.step(e, {"type": "click"}, e[0], True, "clicked Models"))
        blob = json.dumps(r.finish())
        for leak in ("Teams", "budget review", "Slack", "incident update", "New message", "Bitwarden"):
            self.assertNotIn(leak, blob)

    def test_delete_all(self):
        trainrec.set_enabled(True)
        r = trainrec.SessionRecorder("mcp")
        r.step(els(), {"type": "click"}, els()[0], True, "")
        r.finish()
        self.assertEqual(trainrec.delete_all(), 1)
        self.assertEqual(trainrec.status()["episodes"], 0)


if __name__ == "__main__":
    unittest.main()
