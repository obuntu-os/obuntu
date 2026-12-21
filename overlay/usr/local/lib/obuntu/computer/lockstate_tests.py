#!/usr/bin/env python3
"""The lock screen and AI control (computer/lockstate.py, actuator, bin/obuntu-mcp, obuntu-idle-lock).

While the screen is locked computer actions pause: the actuator refuses every input (never types into the lock
screen), the MCP server answers "PAUSED: screen locked", and the optional "don't lock while an AI agent is
working" exception follows its rules. No display, no input injection: the lock is a marker file under
OBUNTU_TESTING.

    cd overlay/usr/local/lib/obuntu && python3 -m unittest -q computer.lockstate_tests
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import importlib.machinery
import json
import os
import pathlib
import sys
import tempfile
import threading
import time
import unittest
from unittest import mock

_TMP = tempfile.mkdtemp(prefix="obuntu-lockstate-tests-")
os.environ.update(HOME=_TMP, XDG_CONFIG_HOME=f"{_TMP}/config", XDG_RUNTIME_DIR=f"{_TMP}/run")
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

import lockstate  # noqa: E402
from computer import HUD_STATE_PATH, actuator  # noqa: E402
from ai import providers as _ap_repo  # noqa: E402,F401  the repo's copy, not an installed one

BIN = pathlib.Path(__file__).resolve().parents[3] / "bin"
mcp = importlib.machinery.SourceFileLoader("obuntu_mcp_lock_under_test", str(BIN / "obuntu-mcp")).load_module()


def lock(on: bool) -> None:
    if on:
        lockstate.FAKE_PATH.parent.mkdir(parents=True, exist_ok=True)
        lockstate.FAKE_PATH.write_text("1\n")
    else:
        lockstate.FAKE_PATH.unlink(missing_ok=True)
    lockstate.forget()


class Base(unittest.TestCase):
    def setUp(self):
        lock(False)
        lockstate.SETTINGS_PATH.unlink(missing_ok=True)

    def tearDown(self):
        lock(False)


class DetectTests(Base):
    def test_marker_decides_under_testing_and_cache_is_short(self):
        self.assertFalse(lockstate.is_locked(0))
        lock(True)
        self.assertTrue(lockstate.is_locked(0))
        lock(False)
        self.assertFalse(lockstate.is_locked(0))

    def test_real_scan_finds_a_lock_program_by_name_and_owner(self):
        names = {"11": "hyprlock\n", "12": "bash\n"}
        with mock.patch.dict(os.environ, {"OBUNTU_TESTING": "0"}), \
             mock.patch("os.listdir", return_value=["11", "12", "self"]), \
             mock.patch("builtins.open", side_effect=lambda p, *a, **k: mock.mock_open(read_data=names[p.split("/")[2]].encode())()), \
             mock.patch("os.stat", return_value=mock.Mock(st_uid=os.getuid())):
            self.assertTrue(lockstate._scan())
        with mock.patch.dict(os.environ, {"OBUNTU_TESTING": "0"}), \
             mock.patch("os.listdir", return_value=["12"]), \
             mock.patch("builtins.open", side_effect=lambda p, *a, **k: mock.mock_open(read_data=b"bash\n")()), \
             mock.patch("os.stat", return_value=mock.Mock(st_uid=os.getuid())):
            self.assertFalse(lockstate._scan())
        with mock.patch.dict(os.environ, {"OBUNTU_TESTING": "0"}), \
             mock.patch("os.listdir", return_value=["11"]), \
             mock.patch("builtins.open", side_effect=lambda p, *a, **k: mock.mock_open(read_data=b"hyprlock\n")()), \
             mock.patch("os.stat", return_value=mock.Mock(st_uid=os.getuid() + 1)):
            self.assertFalse(lockstate._scan(), "another user's lock screen is not ours")


class ActuatorTests(Base):
    METHODS = [("move_cursor", (10, 10)), ("hover", (10, 10)), ("click", (10, 10)), ("drag", (1, 1, 5, 5)),
               ("scroll", ("down",)), ("type_text", ("hunter2",)), ("press_key", ("Return",)),
               ("focus_window", ("firefox", [])), ("open_app", ("firefox", [])), ("open_url", ("https://example.org",))]

    def test_every_input_is_refused_while_locked_and_works_after(self):
        act = actuator.WaylandActuator(dry_run=True)
        lock(True)
        for name, args in self.METHODS:
            ok, msg = getattr(act, name)(*args)
            self.assertFalse(ok, name)
            self.assertIn("screen locked", msg, name)
        lock(False)
        ok, msg = act.type_text("hello")
        self.assertTrue(ok, msg)
        self.assertTrue(act.press_key("Return")[0])

    def test_nothing_reaches_wtype_while_locked(self):
        act = actuator.WaylandActuator()
        lock(True)
        with mock.patch.object(actuator.subprocess, "run") as run, mock.patch.object(actuator, "hypr_dispatch") as disp:
            self.assertFalse(act.type_text("my password", submit=True)[0])
            self.assertFalse(act.press_key("Return")[0])
            run.assert_not_called()
            disp.assert_not_called()


class WaitTests(Base):
    def test_waits_while_locked_then_settles_and_reports(self):
        lock(True)
        events, t = [], {"n": 0}

        def sleep(s):
            t["n"] += 1
            if t["n"] == 3:
                lock(False)
        did = lockstate.wait_while_locked(on_locked=lambda: events.append("locked"), on_settle=lambda: events.append("settle"),
                                          sleep=sleep, settle_s=1.0)
        self.assertTrue(did)
        self.assertEqual(events, ["locked", "settle"])
        self.assertGreaterEqual(t["n"], 3 + 4)           # the settle period was waited out

    def test_not_locked_is_a_no_op_and_stop_ends_the_wait(self):
        self.assertFalse(lockstate.wait_while_locked(sleep=lambda s: None))
        lock(True)
        self.assertTrue(lockstate.wait_while_locked(should_stop=lambda: True, sleep=lambda s: None))


class McpTests(Base):
    def test_computer_tools_answer_paused_and_do_nothing(self):
        s = mcp.ComputerSession()
        s._init = mock.Mock(side_effect=AssertionError("a locked screen must not start a session"))
        lock(True)
        for tool_name, args in [("computer_click", {"x": 5, "y": 5}), ("computer_type", {"text": "pw"}),
                                ("computer_key", {"combo": "Return"}), ("computer_observe", {}),
                                ("computer_open_app", {"name": "firefox"})]:
            out = s.call(tool_name, args)
            self.assertTrue(out.startswith("PAUSED:"), (tool_name, out))
            self.assertIn("screen locked", out)
        s._init.assert_not_called()

    def test_after_unlock_the_same_tool_is_no_longer_paused(self):
        s = mcp.ComputerSession()
        lock(True)
        self.assertTrue(s.call("computer_stop", {}).startswith("Cleared"), "stopping is always allowed")
        s._init = mock.Mock(side_effect=RuntimeError("reached the real work"))
        lock(False)
        with self.assertRaises(RuntimeError):
            s.call("computer_click", {"x": 1, "y": 1})

    def test_pill_says_paused_when_a_session_is_live(self):
        s = mcp.ComputerSession()
        hud = mock.Mock(extra={})
        s._hud, s._monitor = hud, mock.Mock(aborted=False)
        lock(True)
        s.call("computer_click", {"x": 1, "y": 1})
        hud.update.assert_called_with(status="paused", caption="Paused: screen locked")


class DeferTests(Base):
    def test_off_by_default_and_ai_never_holds_the_lock(self):
        self.assertFalse(lockstate.defer_enabled())
        d, why = lockstate.defer_idle_lock(None, lid_closed=False, working=True)
        self.assertFalse(d)
        self.assertIn("off", why)

    def test_on_defers_only_while_an_agent_works_the_owner_is_here_and_not_managed(self):
        lockstate.set_defer(True)
        f = lockstate.defer_idle_lock
        self.assertTrue(f(None, lid_closed=False, working=True)[0])
        self.assertFalse(f(None, lid_closed=False, working=False)[0])
        self.assertFalse(f(None, lid_closed=True, working=True)[0], "lid closed = owner away")
        self.assertFalse(f(None, lid_closed=False, working=True, managed=True)[0], "organisation policy wins")

    def test_gives_up_after_thirty_minutes(self):
        lockstate.set_defer(True)
        t0 = 1_000_000.0
        self.assertTrue(lockstate.defer_idle_lock(t0, now=t0 + 29 * 60, lid_closed=False, working=True)[0])
        self.assertFalse(lockstate.defer_idle_lock(t0, now=t0 + 30 * 60, lid_closed=False, working=True)[0])

    def test_working_means_a_fresh_active_hud(self):
        HUD_STATE_PATH.parent.mkdir(parents=True, exist_ok=True)
        now = time.time()
        HUD_STATE_PATH.write_text(json.dumps({"status": "active", "ts": now - 5}))
        self.assertTrue(lockstate.ai_working(now))
        HUD_STATE_PATH.write_text(json.dumps({"status": "active", "ts": now - 600}))
        self.assertFalse(lockstate.ai_working(now), "a stale HUD is not 'working'")
        HUD_STATE_PATH.write_text(json.dumps({"status": "paused", "ts": now}))
        self.assertFalse(lockstate.ai_working(now))

    def test_idle_lock_script_locks_at_once_by_default(self):
        loader = importlib.machinery.SourceFileLoader("obuntu_idle_lock_under_test", str(BIN / "obuntu-idle-lock"))
        il = loader.load_module()
        with mock.patch.object(il, "_lock") as lk, mock.patch.object(il, "_managed", return_value=False), \
             mock.patch.object(il.time, "sleep", side_effect=AssertionError("must not wait")):
            self.assertEqual(il.run(), 0)
        lk.assert_called_once()

    def test_idle_lock_script_waits_then_locks_when_the_agent_stops(self):
        loader = importlib.machinery.SourceFileLoader("obuntu_idle_lock_under_test2", str(BIN / "obuntu-idle-lock"))
        il = loader.load_module()
        lockstate.set_defer(True)
        answers = iter([True, True, False])
        with mock.patch.object(il, "_lock") as lk, mock.patch.object(il, "_managed", return_value=False), \
             mock.patch.object(lockstate, "ai_working", side_effect=lambda *a, **k: next(answers)), \
             mock.patch.object(lockstate, "owner_away", return_value=False), mock.patch.object(il.time, "sleep"):
            il.run()
        lk.assert_called_once()
        self.assertFalse(il._pidfile().exists(), "the waiting marker is removed")


if __name__ == "__main__":
    unittest.main()
