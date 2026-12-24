#!/usr/bin/env python3
"""Double-Escape kill switch vs Pilot's own typing (no display, no input: files in a temp runtime dir).

wtype uploads its own keymap and the first key it types lands on keycode 9, which Hyprland's
`bindn = , Escape` reports as Escape. Typing "echo" twice within 600 ms used to stop the task.
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import os
import pathlib
import subprocess
import sys
import tempfile
import time
import unittest

_TMP = tempfile.mkdtemp(prefix="obuntu-esc-tests-")
os.environ["XDG_RUNTIME_DIR"] = _TMP
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from computer import actuator, safety  # noqa: E402
from computer import ABORT_FLAG_PATH, ACTIVE_FLAG_PATH, AGENT_TYPING_PATH, LAST_ESC_PATH  # noqa: E402

ESC_SH = pathlib.Path(__file__).resolve().parents[3] / "bin/obuntu-computer-esc"


class EscTests(unittest.TestCase):
    def setUp(self):
        ACTIVE_FLAG_PATH.parent.mkdir(parents=True, exist_ok=True)
        for p in (ABORT_FLAG_PATH, LAST_ESC_PATH, AGENT_TYPING_PATH):
            p.unlink(missing_ok=True)
        ACTIVE_FLAG_PATH.write_text("1")

    def tearDown(self):
        for p in (ABORT_FLAG_PATH, LAST_ESC_PATH, AGENT_TYPING_PATH, ACTIVE_FLAG_PATH):
            p.unlink(missing_ok=True)

    def test_expiry(self):
        now = int(time.time() * 1000)
        self.assertFalse(safety.agent_typing_active(now))
        AGENT_TYPING_PATH.write_text(f"{now + 500}\n")
        self.assertTrue(safety.agent_typing_active(now))
        self.assertFalse(safety.agent_typing_active(now + 501))
        AGENT_TYPING_PATH.write_text("junk")
        self.assertFalse(safety.agent_typing_active(now))

    def test_context_manager_marks_then_short_grace(self):
        with actuator.agent_typing(10):
            until = int(AGENT_TYPING_PATH.read_text())
            self.assertGreater(until, int(time.time() * 1000) + 1000)
            self.assertTrue(safety.agent_typing_active())
        until = int(AGENT_TYPING_PATH.read_text())
        self.assertLessEqual(until, int(time.time() * 1000) + actuator.AGENT_TYPING_GRACE_MS + 5)
        self.assertEqual(AGENT_TYPING_PATH.stat().st_mode & 0o777, 0o600)

    def test_python_handler_ignores_escape_while_pilot_types(self):
        with actuator.agent_typing(4):
            self.assertFalse(safety.handle_escape_press())
            self.assertFalse(safety.handle_escape_press())
        self.assertFalse(ABORT_FLAG_PATH.exists())
        AGENT_TYPING_PATH.unlink()
        # The person's real Esc Esc still stops the task.
        self.assertFalse(safety.handle_escape_press())
        self.assertTrue(safety.handle_escape_press())

    def test_agent_escape_key_never_counts(self):
        """Live-check bug: an MCP agent closing popups with computer_key Escape (Hyprland
        sendshortcut, which the non-consuming Escape bind also sees) tripped Esc Esc."""
        from unittest import mock
        fired = []

        def fake_dispatch(cmd):
            # what Hyprland's `bindn = , Escape` does while the synthetic key goes through
            fired.append(safety.handle_escape_press())
            return True, "ok"
        act = actuator.WaylandActuator()
        act._last_escape_sent = -10.0
        with mock.patch.object(actuator, "hypr_request", return_value={"address": "0xabc"}), \
                mock.patch.object(actuator, "hypr_dispatch", side_effect=fake_dispatch), \
                mock.patch.object(actuator.time, "sleep"):
            for _ in range(3):                       # two MCP sessions pressing Escape back to back
                act._last_escape_sent = -10.0
                self.assertTrue(act.press_key("Escape")[0])
        self.assertEqual(fired, [False, False, False])
        self.assertFalse(ABORT_FLAG_PATH.exists())
        AGENT_TYPING_PATH.unlink()
        self.assertFalse(safety.handle_escape_press())   # the person's own Esc Esc still works
        self.assertTrue(safety.handle_escape_press())

    def test_keys_go_to_the_panel_that_holds_the_keyboard(self):
        """Live bug: with the AI Hub focused, sendshortcut sent Ctrl+A to the app window underneath."""
        from unittest import mock
        sent = []
        act = actuator.WaylandActuator()
        run = lambda cmd, **k: (sent.append(cmd), subprocess.CompletedProcess(cmd, 0, "", ""))[1]
        with mock.patch.object(actuator, "hypr_request", return_value={"address": "0xt3"}), \
                mock.patch.object(actuator, "hypr_dispatch", side_effect=lambda c: (sent.append(c), (True, "ok"))[1]), \
                mock.patch.object(actuator.shutil, "which", return_value="/usr/bin/wtype"), \
                mock.patch.object(actuator.subprocess, "run", side_effect=run):
            with mock.patch.object(act, "_layer_has_keyboard", return_value=True):
                self.assertTrue(act.press_key("ctrl+a")[0])
            self.assertFalse(any("sendshortcut" in str(c) for c in sent))      # never to the window
            self.assertEqual(sent[-1][0], "wtype")
            sent.clear()
            with mock.patch.object(act, "_layer_has_keyboard", return_value=False):
                act.press_key("ctrl+a")
            self.assertIn("address:0xt3", str([x for x in sent if "layers" not in x][0]))                       # app focused: as before

    @unittest.skipUnless(ESC_SH.is_file(), "obuntu-computer-esc not found")
    def test_shell_handler_ignores_escape_while_pilot_types(self):
        env = dict(os.environ, XDG_RUNTIME_DIR=_TMP)
        with actuator.agent_typing(4):
            for _ in range(2):
                subprocess.run(["bash", str(ESC_SH)], env=env, check=True, timeout=10)
            self.assertFalse(ABORT_FLAG_PATH.exists())
            self.assertFalse(LAST_ESC_PATH.exists())
        # Only the suppressed path runs here: past it the script hands over to the installed
        # /usr/bin/waypilot-core, which a test must never touch.

if __name__ == "__main__":
    unittest.main()
