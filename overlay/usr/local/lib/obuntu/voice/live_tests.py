"""Tests for live voice: act the moment a phrase ends, keep listening, follow-ups, corrections.
No microphone, no models, no commands run: Session pieces are driven directly."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import queue
import threading
import time
import unittest
from unittest import mock

from voice import dictate_daemon as dd
from voice import router as vr


class InstantActionTests(unittest.TestCase):
    def test_one_shot_commands_are_instant(self):
        for t in ("volume up", "Mute", "turn on dark mode", "next song", "Hey Obuntu, volume down", "open firefox"):
            self.assertIsNotNone(vr.instant_action(t), t)

    def test_anything_that_could_continue_is_not_instant(self):
        for t in ("open firefox and go to the news", "message Sam on teams", "tell Sam I'm late",
                  "volume up, then open files", "what's using my cpu", "write an email to my manager",
                  "search the web for cheap flights to lisbon and book one"):
            self.assertIsNone(vr.instant_action(t), t)

    def test_early_tasks(self):
        for t in ("message Sam on teams", "order me a nice top", "go to the shop website", "email my manager about"):
            self.assertTrue(vr.early_task(t), t)
        for t in ("volume up", "message Sam", "what's the weather like", "open firefox", "I want the"):
            self.assertFalse(vr.early_task(t), t)

    def test_session_enders(self):
        for t in ("thanks", "thank you", "that's all", "stop listening", "OK, that's it", "never mind"):
            self.assertTrue(vr.ends_session(t), t)
        for t in ("thanks Sam for the notes", "stop the music", "volume up"):
            self.assertFalse(vr.ends_session(t), t)


def fake_session():
    s = dd.Session.__new__(dd.Session)
    s.focus = {"editable": True, "app": "org.gnome.texteditor"}
    s.pending, s.acted, s.busy, s.flash_until = "", False, False, 0.0
    s.task_started, s.last_speak_note = False, 0.0
    s.hud = mock.Mock()
    s.cmd_q = queue.Queue()
    s.stop_ev = threading.Event()
    return s


class SessionDispatchTests(unittest.TestCase):
    def setUp(self):
        import pathlib
        import tempfile
        from computer import amend
        self.am = amend
        self.tmp = tempfile.TemporaryDirectory()
        d = pathlib.Path(self.tmp.name)
        self.p = [mock.patch.object(amend, n, d / f) for n, f in
                  (("AMEND", "amend.jsonl"), ("CURSOR", "amend.cursor"), ("SPEAKING", "speaking.json"))]
        self.p.append(mock.patch.object(amend, "task_running", return_value=False))
        for x in self.p:
            x.start()

    def tearDown(self):
        for x in self.p:
            x.stop()
        self.tmp.cleanup()

    def test_instant_phrase_runs_now_and_never_types(self):
        s = fake_session()
        s._voice_phrase("make it louder" if vr.instant_action("make it louder") else "volume up")
        text, focus = s.cmd_q.get_nowait()
        self.assertTrue(s.acted)
        self.assertFalse(focus["editable"])        # a command, even with a text box focused
        self.assertEqual(s.pending, "")

    def test_vague_request_builds_up_across_pauses_then_runs_once(self):
        s = fake_session()
        s._voice_phrase("I want the")
        s._voice_phrase("report from yesterday on my desktop")
        self.assertTrue(s.cmd_q.empty())            # a pause never splits a request
        s._flush_pending()
        text, focus = s.cmd_q.get_nowait()
        self.assertEqual(text, "I want the report from yesterday on my desktop")
        self.assertEqual(focus, s.focus)

    def test_task_starts_before_you_finish_and_the_rest_refines_it(self):
        s = fake_session()
        s._voice_phrase("message Sam on teams")
        text, focus = s.cmd_q.get_nowait()          # started now, not after you stop
        self.assertEqual(text, "message Sam on teams")
        self.assertFalse(focus["editable"])
        s._voice_phrase("saying I'm running ten minutes late")
        s._voice_phrase("no, Priya instead")
        s._voice_phrase("actually scrap that")
        self.assertTrue(s.cmd_q.empty())
        got = [(c["kind"], c["text"]) for c in self.am.take()]
        self.assertEqual(got, [("amend", "(they kept talking) saying I'm running ten minutes late"),
                               ("amend", "no, Priya instead"), ("cancel", "actually scrap that")])
        self.assertFalse(s.task_started)

    def test_change_reaches_a_task_started_elsewhere(self):
        s = fake_session()
        with mock.patch.object(self.am, "task_running", return_value=True):
            s._voice_phrase("make it Friday not Thursday")
            s._voice_phrase("volume up")            # unrelated quick command still just runs
        self.assertEqual([c["kind"] for c in self.am.take()], ["amend"])
        self.assertEqual(s.cmd_q.get_nowait()[0], "volume up")

    def test_correction_runs_the_new_command(self):
        s = fake_session()
        s._voice_phrase("volume up")
        s._voice_phrase("volume down")             # "no, quieter": the latest wins, in order
        self.assertEqual([s.cmd_q.get_nowait()[0], s.cmd_q.get_nowait()[0]], ["volume up", "volume down"])

    def test_words_after_a_pending_request_join_it_even_if_instant(self):
        s = fake_session()
        s._voice_phrase("open teams and tell Priya")
        s._voice_phrase("mute")                     # part of the message, not a command
        self.assertTrue(s.cmd_q.empty())
        self.assertIn("mute", s.pending)

    def test_thanks_closes_the_window_and_drops_nothing_running(self):
        s = fake_session()
        s._voice_phrase("thanks")
        self.assertTrue(s.stop_ev.is_set())
        self.assertTrue(s.cmd_q.empty())

    def test_worker_runs_in_order_while_listening_continues(self):
        s = fake_session()
        seen = []
        s.d = mock.Mock()
        s.d.handle_text.side_effect = lambda t, f, src: (time.sleep(0.05), seen.append((t, src)))
        s.hud = mock.Mock()
        th = threading.Thread(target=s._worker, daemon=True)
        th.start()
        s._dispatch("volume up")
        s._dispatch("next song")
        s.cmd_q.join()
        s.cmd_q.put(None)
        th.join(2)
        self.assertEqual(seen, [("volume up", "voice-live"), ("next song", "voice-live")])
        self.assertFalse(s.busy)
        self.assertGreater(s.flash_until, 0)


class SettingsTests(unittest.TestCase):
    def test_defaults(self):
        from voice import engine as ve
        self.assertEqual(ve.DEFAULTS["followup_seconds"], 8.0)
        self.assertLess(ve.DEFAULTS["voice_pause"], dd.PAUSE_COMMIT)


if __name__ == "__main__":
    unittest.main()
