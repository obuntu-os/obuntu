#!/usr/bin/env python3
"""Offline tests for computer.verifier (cheap Pilot step checks + the learned-verifier label schema)."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import pathlib
import sys
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from computer import verifier as V  # noqa: E402


def v(cls="mail", title="Mail", wins=(("mail", "Mail"),), els=(("push button", "Send", ""), ("entry", "To", ""), ("label", "Inbox", "")),
      addr="0x1", url=""):
    return {"class": cls, "title": title, "address": addr, "url": url, "windows": sorted(wins), "elements": sorted(els)}


class VerdictTests(unittest.TestCase):
    def test_failed_action_is_an_error(self):
        r = V.verdict(v(), v(), {"type": "click"}, False)
        self.assertEqual(r["effect"], "error")
        self.assertFalse(r["ask_llm"])

    def test_screen_that_did_not_change_is_no_effect_and_worth_saying(self):
        r = V.verdict(v(), v(), {"type": "click"}, True)
        self.assertEqual((r["effect"], r["blocker"]), ("no_effect", "none"))
        self.assertIn("changed nothing", V.note_for(r, "click Send"))

    def test_nothing_readable_means_unsure_not_no_effect_note(self):
        thin = v(els=())
        r = V.verdict(thin, thin, {"type": "click"}, True)
        self.assertTrue(r["ask_llm"])
        self.assertEqual(V.note_for(r), "")

    def test_typed_text_visible_is_worked(self):
        after = v(els=(("entry", "To", "sam@example.org"), ("push button", "Send", ""), ("label", "Inbox", "")))
        r = V.verdict(v(), after, {"type": "type", "text": "sam@example.org"}, True)
        self.assertEqual(r["effect"], "worked")
        self.assertGreaterEqual(r["confidence"], 0.85)

    def test_new_dialog_and_error_and_sign_in_are_blockers(self):
        after = v(wins=(("mail", "Mail"), ("org.gnome.dialog", "Delete this?")))
        r = V.verdict(v(), after, {"type": "click"}, True)
        self.assertEqual(r["blocker"], "dialog")
        self.assertTrue(r["ask_llm"])
        self.assertIn("dialog", V.note_for(r))
        after = v(wins=(("mail", "Mail"), ("app", "Error: could not send")))
        self.assertEqual(V.verdict(v(), after, {"type": "click"}, True)["blocker"], "error_message")
        after = v(wins=(("mail", "Mail"), ("browser", "Sign in to continue")))
        r = V.verdict(v(), after, {"type": "click"}, True)
        self.assertEqual(r["blocker"], "sign_in")
        self.assertIn("never type credentials", V.note_for(r))

    def test_open_only_goal_is_done_when_the_app_is_in_front(self):
        before = v(cls="kitty", title="shell", wins=(("kitty", "shell"),), els=(("label", "x", ""),) * 1)
        after = v(cls="firefox", title="Mozilla Firefox", wins=(("kitty", "shell"), ("firefox", "Mozilla Firefox")), addr="0x2")
        r = V.verdict(before, after, {"type": "open_app", "target": "firefox"}, True, goal="open firefox")
        self.assertEqual(r["goal_done"], "yes")
        self.assertGreaterEqual(r["confidence"], 0.9)

    def test_longer_goals_are_never_declared_done(self):
        after = v(cls="firefox", title="Mozilla Firefox", wins=(("firefox", "Mozilla Firefox"),), addr="0x2")
        for goal in ("open firefox and search for cats", "open firefox, then log in", "find my invoice in firefox"):
            r = V.verdict(v(), after, {"type": "open_app", "target": "firefox"}, True, goal=goal)
            self.assertEqual(r["goal_done"], "unknown", goal)

    def test_goal_is_open_only(self):
        self.assertEqual(V.goal_is_open_only("Open the Firefox app please"), "firefox")
        self.assertEqual(V.goal_is_open_only("go to bbc.co.uk"), "bbc.co.uk")
        self.assertEqual(V.goal_is_open_only("open firefox and then x"), "")
        self.assertEqual(V.goal_is_open_only("message sam"), "")


class TrainingRowTests(unittest.TestCase):
    EP = {"id": "e1", "goal": "set dark mode", "status": "success", "split": "train", "steps": [
        {"n": 1, "obs": {"elements": [{"role": "button", "name": "Appearance"}], "active": {"class": "settings", "title": "Settings"}},
         "action": {"type": "click", "target": "Appearance"}, "result": {"ok": True}},
        {"n": 2, "obs": {"elements": [{"role": "button", "name": "Appearance"}, {"role": "switch", "name": "Dark"}],
                         "active": {"class": "settings", "title": "Settings"}},
         "action": {"type": "click", "target": "Dark"}, "result": {"ok": True}, "obs_after": {
            "elements": [{"role": "button", "name": "Appearance"}, {"role": "switch", "name": "Dark", "value": "on"}],
            "active": {"class": "settings", "title": "Settings"}}},
    ]}

    def test_rows_have_schema_signals_and_weak_labels(self):
        rows = V.rows_from_episode(self.EP)
        self.assertEqual(len(rows), 2)
        self.assertTrue(all(r["schema"] == V.SCHEMA and r["label_source"] == "weak:trajectory" for r in rows))
        self.assertEqual([r["label"]["goal_done"] for r in rows], ["no", "yes"])        # only the last step of a success
        self.assertEqual(rows[0]["label"]["effect"], "worked")
        for r in rows:
            self.assertIn(r["label"]["effect"], V.EFFECT)
            self.assertIn(r["label"]["blocker"], V.BLOCKER)
            self.assertIn(r["label"]["goal_done"], V.GOAL_DONE)

    def test_failed_episode_has_no_done_label_and_eval_episodes_are_refused(self):
        ep = dict(self.EP, status="fail")
        self.assertTrue(all(r["label"]["goal_done"] == "no" for r in V.rows_from_episode(ep)))
        self.assertEqual(V.rows_from_episode(dict(self.EP, split="eval")), [])
        self.assertEqual(V.rows_from_episode(dict(self.EP, eval_only=True)), [])

    def test_unreadable_steps_are_skipped(self):
        self.assertEqual(V.rows_from_episode({"status": "success", "steps": [{"n": 1, "obs": None, "action": {}}]}), [])


if __name__ == "__main__":
    unittest.main()
