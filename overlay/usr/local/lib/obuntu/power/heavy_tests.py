"""Tests for power/heavy.py: the quota mapping, the systemd-run wrapper, the setting, and the
back-off with fake temperatures and a fake clock. No systemd, no real sensors."""
import pathlib
import tempfile
import unittest

from power import heavy as h


class Quota(unittest.TestCase):
    def test_levels(self):
        self.assertEqual(h.quota("light", 8), "200%")        # 25% of 8 cores
        self.assertEqual(h.quota("normal", 8), "400%")       # default: at most half of the cores
        self.assertEqual(h.quota("full", 8), "")             # no cap
        self.assertEqual(h.quota("normal", 1), "50%")
        self.assertEqual(h.quota("bogus", 4), "200%")        # unknown falls back to Normal
        self.assertEqual(h.quota("light", 1), "25%")

    def test_default_is_at_most_half(self):
        self.assertLessEqual(h.LEVELS[h.DEFAULT_LEVEL], 50)

    def test_wrap(self):
        a = h.wrap(["qemu-system-x86_64", "-m", "2G"], "normal", 8)
        self.assertEqual(a[:5], ["systemd-run", "--user", "--scope", "--quiet", "--collect"])
        self.assertIn("--slice=obuntu-heavy.slice", a)
        self.assertIn("CPUQuota=400%", a)
        self.assertEqual(a[a.index("--") + 1:], ["nice", "-n", "19", "ionice", "-c", "3", "qemu-system-x86_64", "-m", "2G"])
        f = h.wrap(["x"], "full", 8)
        self.assertIn("CPUQuota=", f)
        self.assertNotIn("CPUQuota=400%", f)
        self.assertIn("10", f[f.index("nice") + 2])
        self.assertEqual(f[f.index("ionice") + 1:f.index("ionice") + 3], ["-c", "2"])


class Setting(unittest.TestCase):
    def test_roundtrip_and_default(self):
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d) / "obuntu" / "background-ai.json"
            self.assertEqual(h.get_level(p), "normal")
            self.assertEqual(h.set_level("light", p), "light")
            self.assertEqual(h.get_level(p), "light")
            with self.assertRaises(ValueError):
                h.set_level("max", p)
            p.write_text("not json")
            self.assertEqual(h.get_level(p), "normal")

    def test_config_path_follows_xdg(self):
        self.assertEqual(h.config_path({"XDG_CONFIG_HOME": "/x"}), pathlib.Path("/x/obuntu/background-ai.json"))
        self.assertEqual(h.config_path({"HOME": "/home/u"}), pathlib.Path("/home/u/.config/obuntu/background-ai.json"))


class Reexec(unittest.TestCase):
    def test_noop_inside_slice_or_off(self):
        # would exec systemd-run if it did anything; these must simply return
        h.reexec(["x"], env={"XDG_RUNTIME_DIR": "/nonexistent"}, cgroup="0::/user.slice/obuntu-heavy.slice/run-1.scope")
        h.reexec(["x"], env={"XDG_RUNTIME_DIR": "/tmp", "OBUNTU_HEAVY": "off"}, cgroup="")
        h.reexec(["x"], env={}, cgroup="")                    # no user session
        self.assertTrue(h.in_slice("0::/user.slice/obuntu-heavy.slice/run-1.scope"))
        self.assertFalse(h.in_slice("0::/user.slice/app.slice/x.service"))


class Backoff(unittest.TestCase):
    def test_pauses_after_30s_over_90(self):
        b = h.Backoff()
        self.assertEqual(b.feed(91, 0), "")
        self.assertEqual(b.feed(95, 29), "")
        self.assertEqual(b.feed(92, 30), "pause")
        self.assertTrue(b.paused)

    def test_a_dip_resets_the_timer(self):
        b = h.Backoff()
        b.feed(95, 0)
        b.feed(85, 20)                                       # below 90: start over
        self.assertEqual(b.feed(95, 25), "")
        self.assertEqual(b.feed(95, 54), "")
        self.assertEqual(b.feed(95, 55), "pause")

    def test_exactly_90_is_not_hot(self):
        b = h.Backoff()
        b.feed(90, 0)
        self.assertEqual(b.feed(90, 100), "")

    def test_resumes_below_80_only(self):
        b = h.Backoff()
        b.feed(95, 0)
        b.feed(95, 31)
        self.assertEqual(b.feed(85, 40), "")                # between 80 and 90: stay paused
        self.assertEqual(b.feed(80, 41), "")                # 80 is not below 80
        self.assertEqual(b.feed(79.9, 42), "resume")
        self.assertFalse(b.paused)
        self.assertEqual(b.feed(95, 43), "")                # a fresh 30 s window
        self.assertEqual(b.feed(95, 73), "pause")

    def test_unknown_temperature_changes_nothing(self):
        b = h.Backoff()
        b.feed(95, 0)
        self.assertEqual(b.feed(None, 100), "")
        self.assertEqual(b.feed(95, 31), "pause")

    def test_guard_freezes_thaws_notifies_and_thaws_on_exit(self):
        temps = iter([70, 95, 95, 95, 95, 95, 95, 95, 70])     # 5 s steps
        t = [0.0]
        log = []
        n = [0]

        def read():
            n[0] += 1
            return next(temps, None)

        def clock():
            t[0] += 5
            return t[0]

        h.guard(stop=lambda: n[0] >= 9, interval=0, read=read, clock=clock,
                freeze=lambda: log.append("freeze"), thaw=lambda: log.append("thaw"),
                notify=lambda title, body: log.append("notify:" + title))
        self.assertEqual(log, ["freeze", "notify:Background work paused", "thaw", "notify:Background work resumed"])

    def test_guard_thaws_if_stopped_while_paused(self):
        temps = iter([95] * 12)
        t = [0.0]
        log = []
        n = [0]

        def read():
            n[0] += 1
            return next(temps)

        def clock():
            t[0] += 5
            return t[0]

        h.guard(stop=lambda: n[0] >= 10, interval=0, read=read, clock=clock,
                freeze=lambda: log.append("freeze"), thaw=lambda: log.append("thaw"), notify=lambda *a: None)
        self.assertEqual(log, ["freeze", "thaw"])

    def test_cpu_temp_from_fake_sysfs(self):
        with tempfile.TemporaryDirectory() as d:
            r = pathlib.Path(d)
            z = r / "sys/class/thermal/thermal_zone0"
            z.mkdir(parents=True)
            (z / "type").write_text("TSKN\n")
            (z / "temp").write_text("30000\n")
            self.assertIsNone(h.cpu_temp(r))
            z = r / "sys/class/thermal/thermal_zone1"
            z.mkdir()
            (z / "type").write_text("x86_pkg_temp\n")
            (z / "temp").write_text("79000\n")
            self.assertEqual(h.cpu_temp(r), 79.0)


class Cli(unittest.TestCase):
    BIN = pathlib.Path(__file__).resolve().parents[3] / "bin"

    def run_cli(self, tool, *args, cfg):
        import os
        import subprocess
        import sys
        env = dict(os.environ, XDG_CONFIG_HOME=cfg, OBUNTU_TESTING="1")
        return subprocess.run([sys.executable, str(self.BIN / tool), *args], capture_output=True, text=True, env=env, timeout=30)

    def test_heavy_level_and_status(self):
        import json
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(self.run_cli("obuntu-heavy", "level", cfg=d).stdout.strip(), "normal")
            self.assertEqual(self.run_cli("obuntu-heavy", "level", "light", cfg=d).stdout.strip(), "light")
            st = json.loads(self.run_cli("obuntu-heavy", "status", "--json", cfg=d).stdout)
            self.assertEqual((st["level"], st["label"]), ("light", "Light"))
            self.assertEqual(self.run_cli("obuntu-heavy", "level", "max", cfg=d).returncode, 2)

    def test_cooling_rejects_unknown_mode_and_root_half_needs_root(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(self.run_cli("obuntu-cooling", "set", "turbo", cfg=d).returncode, 2)
            import os
            if os.geteuid() != 0:
                self.assertEqual(self.run_cli("obuntu-cooling", "root-set", "cool", cfg=d).returncode, 2)


if __name__ == "__main__":
    unittest.main()
