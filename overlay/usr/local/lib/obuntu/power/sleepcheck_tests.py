"""Tests for power/sleepcheck.py on a pretend laptop: no real sleep, no real battery."""
import pathlib
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
from power import sleepcheck as sc  # noqa: E402

PS = "/sys/class/power_supply/"
ST = "/sys/power/suspend_stats/"


class Laptop(unittest.TestCase):
    def setUp(self):
        t = tempfile.TemporaryDirectory()
        self.addCleanup(t.cleanup)
        self.root, self.clock, self.calls = pathlib.Path(t.name), 1_800_000_000.0, []
        self.env = sc.Env(t.name, wall=lambda: self.clock, boot=lambda: self.clock - 1000, run=lambda a, **k: self.calls.append(a))
        self.w("/sys/power/mem_sleep", "[s2idle] deep")
        self.w(ST + "success", 3)
        self.w(ST + "max_hw_sleep", 10 ** 11)
        self.w(ST + "last_hw_sleep", 0)
        self.w(PS + "BAT0/type", "Battery")
        self.w(PS + "BAT0/voltage_min_design", 11_400_000)
        self.w(PS + "BAT0/charge_full", 5_000_000)
        self.w(PS + "AC/type", "Mains")
        self.w(PS + "AC/online", 0)
        self.w(PS + "mouse/type", "Battery")            # a mouse's battery is not the laptop's
        self.w(PS + "mouse/scope", "Device")
        self.w(PS + "mouse/energy_now", 1)
        self.w(PS + "mouse/energy_full", 10 ** 9)
        self.charge(80)

    def w(self, p, v):
        f = self.root / p.lstrip("/")
        f.parent.mkdir(parents=True, exist_ok=True)
        f.write_text(f"{v}\n")

    def charge(self, pct):
        self.w(PS + "BAT0/charge_now", int(5_000_000 * pct / 100))

    def sleep(self, hours, left, deep=0.95, action="suspend", slept=True, plug=None):
        sc.before(self.env, action)
        self.clock += hours * 3600
        self.charge(left)
        if plug is not None:
            self.w(PS + "AC/online", plug)
        if slept:
            self.w(ST + "success", int(self.env.read(ST + "success")) + 1)
            self.w(ST + "last_hw_sleep", int(hours * 3600e6 * deep))
        return sc.after(self.env, action)

    def test_a_good_night(self):
        r = self.sleep(8, 76)
        self.assertEqual((r["secs"], r["lost_pct"], r["deep"], r["verdict"]), (28800, 4.0, 0.95, "good"))
        self.assertAlmostEqual(r["watts"], 57 * 0.04 / 8, delta=0.02)
        w = sc.words(r)
        self.assertEqual((w["title"], w["text"], w["hint"]), ("Asleep for 8 h", "Used 4% of the battery, deep sleep 95% of the time", ""))

    def test_a_night_that_never_slept_deeply(self):
        self.w("/sys/bus/usb/devices/1-1/removable", "removable")
        self.w("/sys/bus/usb/devices/1-1/product", "USB Dock")
        self.w("/sys/bus/usb/devices/1-2/removable", "fixed")
        r = self.sleep(6, 50, deep=0.02)
        self.assertEqual(r["verdict"], "bad")
        self.assertIn("without USB Dock plugged in", sc.words(r)["hint"])

    def test_deep_but_hungry_and_the_middle_ground(self):
        self.assertEqual(self.sleep(5, 60)["verdict"], "bad")          # 4% an hour
        self.assertEqual(self.sleep(5, 55)["verdict"], "fair")         # 1% an hour
        self.assertEqual(self.sleep(5, 53, deep=0.6)["verdict"], "fair")

    def test_no_battery_figure_when_it_was_plugged_in_at_either_end(self):
        r = self.sleep(8, 76, plug=1)
        self.assertNotIn("lost_pct", r)
        self.assertEqual(r["verdict"], "good")                          # the depth is still known
        self.assertNotIn("lost_pct", self.sleep(8, 70, plug=0))

    def test_a_refused_or_short_sleep_says_nothing(self):
        self.assertIsNone(self.sleep(1, 79, slept=False))
        self.assertEqual(self.sleep(0.05, 79, deep=0)["verdict"], "short")
        self.assertFalse(sc.words(sc._load(self.env, "history.json", [])[-1])["hint"])

    def test_without_a_depth_counter_only_the_battery_judges(self):
        self.w(ST + "max_hw_sleep", 0)
        r = self.sleep(8, 76)
        self.assertNotIn("deep", r)
        self.assertEqual(r["verdict"], "good")
        self.w("/sys/power/mem_sleep", "s2idle [deep]")
        self.assertEqual(self.sleep(8, 72)["kind"], "deep")

    def test_hibernation_is_told_as_off_and_does_not_disturb_the_sleep_before_it(self):
        sc.before(self.env, "suspend")
        sc.before(self.env, "hibernate")                                # suspend-then-hibernate, written up late
        self.clock += 7200
        self.w(ST + "success", 4)
        self.assertEqual(sc.after(self.env, "suspend")["kind"], "s2idle")
        r = sc.after(self.env, "hibernate")
        self.assertEqual((r["kind"], r["verdict"], sc.words(r)["title"]), ("hibernate", "good", "Off (hibernated) for 2 h"))

    def test_told_once_a_week_and_only_when_bad(self):
        self.assertFalse(sc.worth_telling(self.env, self.sleep(8, 76)))
        bad = self.sleep(6, 40, deep=0)
        self.assertTrue(sc.worth_telling(self.env, bad))
        self.assertFalse(sc.worth_telling(self.env, bad))
        self.clock += 8 * 86400
        self.assertTrue(sc.worth_telling(self.env, bad))

    def test_status_shows_the_last_real_sleep_and_history_stays_small(self):
        self.assertIsNone(sc.status(self.env)["last"])
        for _ in range(70):
            self.charge(80)
            self.sleep(8, 76)
        self.sleep(0.05, 76)
        s = sc.status(self.env)
        self.assertEqual((s["count"], s["last"]["secs"], s["recent"]), (sc.KEEP, 28800, {"nights": 10, "good": 10}))

    def test_a_desktop_without_a_battery(self):
        for f in ("type",):
            self.w(PS + "BAT0/" + f, "UPS")
        self.assertIsNone(sc.battery(self.env))
        self.assertNotIn("lost_pct", self.sleep(8, 76))

    def test_the_hook_is_a_valid_script(self):
        h = pathlib.Path(__file__).resolve().parents[4] / "lib/systemd/system-sleep/obuntu-sleep-check"
        if not h.is_file():
            h = pathlib.Path("/usr/lib/systemd/system-sleep/obuntu-sleep-check")
        self.assertEqual(subprocess.run(["sh", "-n", str(h)]).returncode, 0)


if __name__ == "__main__":
    unittest.main()
