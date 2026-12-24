#!/usr/bin/env python3
import datetime
import tempfile
import threading
import unittest

from security import qualys_ondemand as Q


class FakeSystem(Q.System):
    def __init__(self, root: str, installed: bool = True, svc: str = "active", timer: str = "disabled"):
        super().__init__(root)
        self.installed = installed
        self.svc = svc
        self.timer = timer
        self.cmds: list[tuple[str, ...]] = []
        self.slept = 0.0
        self.now = datetime.datetime(2026, 12, 24, 11, 0, 0, tzinfo=datetime.timezone.utc)

    def run(self, *cmd: str, timeout: float = 30):
        self.cmds.append(cmd)
        if cmd[:2] == ("dpkg-query", "-W"):
            return (0, "install ok installed\t6.3.0", "") if self.installed else (1, "", "not found")
        if cmd == ("systemctl", "is-active", Q.AGENT_SVC):
            return (0 if self.svc == "active" else 3, self.svc, "")
        if cmd == ("systemctl", "is-enabled", Q.TIMER_UNIT):
            return (0 if self.timer == "enabled" else 1, self.timer, "")
        if cmd == ("systemctl", "disable", "--now", Q.AGENT_SVC):
            self.svc = "inactive"
            return (0, "", "")
        if cmd == ("systemctl", "enable", "--now", Q.AGENT_SVC):
            self.svc = "active"
            return (0, "", "")
        if cmd == ("systemctl", "start", Q.AGENT_SVC):
            self.svc = "active"
            return (0, "", "")
        if cmd == ("systemctl", "stop", Q.AGENT_SVC):
            self.svc = "inactive"
            return (0, "", "")
        if cmd == ("systemctl", "enable", "--now", Q.TIMER_UNIT):
            self.timer = "enabled"
            return (0, "", "")
        if cmd == ("systemctl", "disable", "--now", Q.TIMER_UNIT):
            self.timer = "disabled"
            return (0, "", "")
        return (0, "", "")

    def now_utc(self):
        return self.now

    def sleep(self, secs: float):
        self.slept += secs


class QualysOnDemandTests(unittest.TestCase):
    def test_not_installed(self):
        with tempfile.TemporaryDirectory() as tmp:
            s = FakeSystem(tmp, installed=False)
            st = Q.status(s)
            self.assertFalse(st["installed"])
            with self.assertRaises(RuntimeError):
                Q.set_mode(s, "on-demand")

    def test_mode_switch_and_checkin_lifecycle(self):
        with tempfile.TemporaryDirectory() as tmp:
            s = FakeSystem(tmp, installed=True, svc="active", timer="disabled")
            st = Q.set_mode(s, "on-demand", minutes=10)
            self.assertEqual(st["mode"], "on-demand")
            self.assertEqual(st["checkin_minutes"], 10)
            self.assertEqual(st["service"], "inactive")
            self.assertEqual(st["timer"], "enabled")
            self.assertFalse(st["fresh"])

            # Run a check-in window: starts agent, sleeps 10m, records timestamp, stops agent again.
            st2 = Q.run_checkin(s)
            self.assertEqual(s.slept, 600.0)
            self.assertEqual(st2["service"], "inactive")
            self.assertTrue(st2["fresh"])
            self.assertEqual(st2["checkin_age_hours"], 0.0)

            # Advance clock 80 hours -> stale/overdue
            s.now += datetime.timedelta(hours=80)
            st3 = Q.status(s)
            self.assertFalse(st3["fresh"])
            self.assertEqual(st3["checkin_age_hours"], 80.0)

            # Switch back to always-on
            st4 = Q.set_mode(s, "always")
            self.assertEqual(st4["mode"], "always")
            self.assertEqual(st4["service"], "active")
            self.assertEqual(st4["timer"], "disabled")

    def test_interrupted_checkin_still_stops_agent_without_marking_fresh(self):
        with tempfile.TemporaryDirectory() as tmp:
            s = FakeSystem(tmp, installed=True, svc="inactive", timer="enabled")
            Q.write_config(s, "on-demand", 15)
            ev = threading.Event()
            ev.set()
            st = Q.run_checkin(s, stop_event=ev)
            self.assertEqual(st["service"], "inactive")
            self.assertIsNone(st["last_checkin"])


if __name__ == "__main__":
    unittest.main()
