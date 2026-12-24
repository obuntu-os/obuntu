"""Tests for power/cooling.py: profile mapping, PPD coordination, firmware attribute detection on a
fake sysfs, the root half and the daemon. No real sysfs, no pkexec, no powerprofilesctl."""
import contextlib
import io
import json
import os
import pathlib
import signal
import subprocess
import sys
import tempfile
import threading
import time
import unittest

from power import cooling as c


def w(root, rel, text):
    p = pathlib.Path(root) / rel.lstrip("/")
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(text + "\n")
    return p


class Fake:
    """A laptop: platform profile, hwmon, thermal zones, a Dell-style thermal attribute, PPD."""

    def __init__(self, platform="quiet", choices="cool quiet balanced performance", ppd="power-saver",
                 fw=True, admin=False, bios="Quiet"):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.tmp.name)
        self.ppd = ppd
        self.holds = []                                         # [(profile, app, reason)]
        self.calls = []
        if choices is not None:
            w(self.root, c.PLATFORM, platform)
            w(self.root, c.PLATFORM_CHOICES, choices)
        w(self.root, c.BOOT_ID, "boot-1")
        if fw:
            d = "/sys/class/firmware-attributes/dell-wmi-sysman"
            a = d + "/attributes/ThermalManagement"
            w(self.root, a + "/possible_values", "Optimized;Cool;Quiet;UltraPerformance")
            w(self.root, a + "/current_value", bios)
            w(self.root, d + "/attributes/pending_reboot", "0")
            w(self.root, d + "/authentication/Admin/is_enabled", "1" if admin else "0")
        for i, (t, v) in enumerate((("x86_pkg_temp", 61500), ("TSKN", 38000), ("acpitz", 99000))):
            z = "/sys/class/thermal/thermal_zone%d" % i
            w(self.root, z + "/type", t)
            w(self.root, z + "/temp", str(v))
        w(self.root, "/sys/class/hwmon/hwmon3/name", "dell_smm")
        w(self.root, "/sys/class/hwmon/hwmon3/fan1_input", "2400")
        w(self.root, "/sys/class/hwmon/hwmon4/name", "dell_ddv")
        w(self.root, "/sys/class/hwmon/hwmon4/fan1_input", "9999")      # same fan: first sensor wins
        w(self.root, "/sys/class/hwmon/hwmon4/fan2_input", "2600")
        w(self.root, "/sys/class/hwmon/hwmon4/fan2_label", "CPU fan")
        self.env = c.Env(root=self.root, runner=self.run)

    def run(self, argv):
        self.calls.append(argv)
        if argv[:2] == ["powerprofilesctl", "get"]:
            return 0, self.ppd + "\n", ""
        if argv[:2] == ["powerprofilesctl", "set"]:
            self.ppd = argv[2]
            plat = {"power-saver": "quiet", "balanced": "balanced", "performance": "performance"}[argv[2]]
            w(self.root, c.PLATFORM, plat)                     # PPD writes the platform profile itself
            return 0, "", ""
        if argv[:1] == ["busctl"] and argv[-1] == "ActiveProfileHolds":
            data = [{"Profile": {"type": "s", "data": p}, "ApplicationId": {"type": "s", "data": a},
                     "Reason": {"type": "s", "data": r}} for p, a, r in self.holds]
            return 0, json.dumps({"type": "aa{sv}", "data": data}), ""
        return 127, "", "no such command"

    def fwval(self):
        return (self.root / "sys/class/firmware-attributes/dell-wmi-sysman/attributes/ThermalManagement/current_value").read_text().strip()

    def plat(self):
        return (self.root / c.PLATFORM.lstrip("/")).read_text().strip()

    def close(self):
        self.tmp.cleanup()


class Mapping(unittest.TestCase):
    def test_platform_for_with_and_without_cool(self):
        self.assertEqual(c.platform_for("cool", ["cool", "quiet", "balanced", "performance"]), "cool")
        self.assertEqual(c.platform_for("cool", ["quiet", "balanced", "performance"]), "balanced")
        self.assertEqual(c.platform_for("quiet", ["low-power", "balanced"]), "low-power")
        self.assertEqual(c.platform_for("performance", ["balanced"]), "")

    def test_ppd_profile_per_mode(self):
        self.assertEqual({m: c.INFO[m]["ppd"] for m in c.MODES},
                         {"cool": "balanced", "balanced": "balanced", "quiet": "power-saver", "performance": "performance"})

    def test_adopt_ppd(self):
        self.assertEqual(c.adopt_ppd("cool", "balanced"), "cool")          # compatible: keep Cool
        self.assertEqual(c.adopt_ppd("cool", "power-saver"), "quiet")
        self.assertEqual(c.adopt_ppd("quiet", "performance"), "performance")
        self.assertEqual(c.adopt_ppd("quiet", ""), "quiet")
        self.assertEqual(c.adopt_ppd("quiet", "weird"), "quiet")


class Firmware(unittest.TestCase):
    def test_dell_detected(self):
        f = Fake()
        fw = c.fw_thermal(f.env)
        self.assertEqual((fw["driver"], fw["attr"], fw["current"], fw["admin_pw"]), ("dell-wmi-sysman", "ThermalManagement", "Quiet", False))
        self.assertEqual(fw["values"], {"cool": "Cool", "balanced": "Optimized", "quiet": "Quiet", "performance": "UltraPerformance"})
        f.close()

    def test_none_without_firmware_attributes(self):
        f = Fake(fw=False)
        self.assertEqual(c.fw_thermal(f.env), {})
        f.close()

    def test_other_vendor_attribute_name(self):
        f = Fake(fw=False)
        a = "/sys/class/firmware-attributes/think-lmi/attributes/Thermal Mode"
        w(f.root, a + "/possible_values", "Quiet;Balanced;Performance")
        w(f.root, a + "/current_value", "Balanced")
        fw = c.fw_thermal(f.env)
        self.assertEqual((fw["driver"], fw["values"]["balanced"], fw["values"]["cool"], fw["values"]["performance"]), ("think-lmi", "Balanced", "", "Performance"))
        f.close()

    def test_unrelated_attribute_ignored(self):
        f = Fake(fw=False)
        a = "/sys/class/firmware-attributes/dell-wmi-sysman/attributes/SecureBoot"
        w(f.root, a + "/possible_values", "Enabled;Disabled")
        self.assertEqual(c.fw_thermal(f.env), {})
        f.close()

    def test_admin_password_detected(self):
        f = Fake(admin=True)
        self.assertTrue(c.fw_thermal(f.env)["admin_pw"])
        f.close()


class Sensors(unittest.TestCase):
    def test_temps_and_fans(self):
        f = Fake()
        self.assertEqual(c.temps(f.env), {"cpu": 61.5, "skin": 38.0})
        self.assertEqual(c.fans(f.env), [{"label": "Fan 1", "rpm": 2400}, {"label": "CPU fan", "rpm": 2600}])
        w(f.root, "/sys/class/hwmon/hwmon4/fan2_label", "Fan 1")
        w(f.root, "/sys/class/hwmon/hwmon3/fan1_label", "Fan 1")
        self.assertEqual([x["label"] for x in c.fans(f.env)], ["Fan 1", "Fan 2"])
        f.close()

    def test_missing_sensors(self):
        f = Fake(choices=None, fw=False)
        for z in (f.root / "sys/class/thermal").glob("thermal_zone*"):
            (z / "type").write_text("acpitz\n")
        self.assertEqual(c.temps(f.env), {"cpu": None, "skin": None})
        self.assertEqual(c.status(f.env)["supported"], True)       # PPD still answers
        f.close()


class SetMode(unittest.TestCase):
    def test_plan_skips_root_when_nothing_changes(self):
        f = Fake(platform="cool", ppd="balanced", bios="Cool")
        c.save_state(f.env, {"mode": "cool", "bios_value": "Cool"})
        p = c.plan(f.env, "cool")
        self.assertFalse(p["needs_root"])
        f.close()

    def test_plan_needs_root_for_a_change(self):
        f = Fake()
        p = c.plan(f.env, "cool")
        self.assertEqual((p["platform"], p["bios_value"], p["needs_root"], p["bios_todo"]), ("cool", "Cool", True, True))
        with self.assertRaises(ValueError):
            c.plan(f.env, "turbo")
        f.close()

    def test_set_cool_end_to_end(self):
        f = Fake()                                         # the laptop as found: Quiet, power-saver
        self.assertTrue(c.set_ppd(f.env, "cool"))          # user half: PPD to balanced (kernel -> balanced)
        self.assertEqual((f.ppd, f.plat()), ("balanced", "balanced"))
        self.assertTrue(c.plan(f.env, "cool")["needs_root"])
        res = c.apply_root(f.env, "cool")
        self.assertTrue(res["ok"])
        self.assertEqual((f.plat(), f.fwval(), f.ppd), ("cool", "Cool", "balanced"))
        self.assertTrue(res["restart"])
        self.assertEqual(c.load_state(f.env)["mode"], "cool")
        st = c.status(f.env)
        self.assertEqual((st["mode"], st["restart"]), ("cool", True))
        self.assertFalse(c.plan(f.env, "cool")["needs_root"])          # a second set asks for no password
        f.close()

    def test_bios_rewrite_skipped_when_already_right(self):
        f = Fake(bios="Cool")
        before = (f.root / "sys/class/firmware-attributes/dell-wmi-sysman/attributes/ThermalManagement/current_value").stat().st_mtime_ns
        res = c.apply_root(f.env, "cool")
        self.assertFalse(res["restart"])
        self.assertEqual(f.fwval(), "Cool")
        self.assertEqual(before, (f.root / "sys/class/firmware-attributes/dell-wmi-sysman/attributes/ThermalManagement/current_value").stat().st_mtime_ns)
        f.close()

    def test_admin_password_leaves_bios_alone(self):
        f = Fake(admin=True)
        res = c.apply_root(f.env, "cool")
        self.assertEqual((f.plat(), f.fwval()), ("cool", "Quiet"))
        self.assertFalse(res["restart"])
        self.assertTrue(any("password" in n for n in res["notes"]))
        self.assertFalse(c.status(f.env)["restart"])
        f.close()

    def test_no_cool_profile_falls_back_to_balanced(self):
        f = Fake(choices="quiet balanced performance")
        c.apply_root(f.env, "cool")
        self.assertEqual(f.plat(), "balanced")
        f.close()

    def test_restart_flag_from_firmware_and_boot_id(self):
        f = Fake()
        c.apply_root(f.env, "quiet")
        c.save_state(f.env, dict(c.load_state(f.env), bios_changed=True, boot_id="boot-1"))
        self.assertTrue(c.status(f.env)["restart"])
        w(f.root, c.BOOT_ID, "boot-2")                       # restarted since
        self.assertFalse(c.status(f.env)["restart"])
        w(f.root, "/sys/class/firmware-attributes/dell-wmi-sysman/attributes/pending_reboot", "1")
        self.assertTrue(c.status(f.env)["restart"])
        f.close()

    def test_status_shape(self):
        f = Fake()
        st = c.status(f.env)
        json.dumps(st)
        self.assertEqual([o["id"] for o in st["options"]], ["cool", "balanced", "quiet", "performance"])
        self.assertEqual((st["mode"], st["platform"], st["ppd"]), ("quiet", "quiet", "power-saver"))
        self.assertTrue(all(o["available"] for o in st["options"]))
        f.close()


class Daemon(unittest.TestCase):
    def test_reapplies_after_ppd_or_restart_reset(self):
        f = Fake(platform="balanced", ppd="balanced")
        c.save_state(f.env, {"mode": "cool"})
        self.assertEqual(c.reconcile(f.env), "reapplied")
        self.assertEqual(f.plat(), "cool")
        f.calls.clear()
        self.assertEqual(c.reconcile(f.env), "")                   # nothing to do any more
        self.assertEqual(f.calls, [])                              # and no process is started to find out
        f.close()

    def test_follows_a_ppd_change_instead_of_fighting(self):
        f = Fake(platform="cool", ppd="balanced")
        c.save_state(f.env, {"mode": "cool"})
        f.run(["powerprofilesctl", "set", "power-saver"])          # the person picks Power saver
        self.assertEqual(c.reconcile(f.env), "adopted:quiet")
        self.assertEqual(f.plat(), "quiet")                        # untouched by us
        self.assertEqual(c.load_state(f.env)["mode"], "quiet")
        f.run(["powerprofilesctl", "set", "performance"])
        self.assertEqual(c.reconcile(f.env), "adopted:performance")
        f.close()

    def test_a_switch_it_follows_is_logged_and_named(self):
        f = Fake(platform="cool", ppd="balanced")
        c.save_state(f.env, {"mode": "cool"})
        f.run(["powerprofilesctl", "set", "performance"])          # a script or the power menu
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            self.assertEqual(c.reconcile(f.env), "adopted:performance")
        self.assertIn("changed to performance outside Cooling", err.getvalue())
        ch = c.status(f.env)["changed"]
        self.assertEqual((ch["from"], ch["to"], ch["from_label"]), ("cool", "performance", "Cool"))
        with contextlib.redirect_stderr(io.StringIO()):
            c.apply_root(f.env, "cool")                            # choosing it again clears the note
        self.assertIsNone(c.status(f.env)["changed"])
        f.close()

    def test_an_app_holding_performance_is_followed_but_never_saved(self):
        f = Fake(platform="cool", ppd="balanced")
        c.save_state(f.env, {"mode": "cool"})
        f.holds = [("performance", "bench.py", "GPU benchmark")]
        f.run(["powerprofilesctl", "set", "performance"])
        with contextlib.redirect_stderr(io.StringIO()) as err:
            self.assertEqual(c.reconcile(f.env), "held:bench.py")
            self.assertEqual(c.reconcile(f.env), "held:bench.py")
        self.assertEqual(err.getvalue().count("asked for Performance"), 1)   # said once, not every tick
        self.assertEqual(c.load_state(f.env)["mode"], "cool")
        self.assertEqual(f.plat(), "performance")                  # not fought while held
        self.assertEqual(c.status(f.env)["held_by"]["back_to"], "Cool")
        f.holds = []
        f.run(["powerprofilesctl", "set", "balanced"])             # PPD drops the hold
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(c.reconcile(f.env), "reapplied")
        self.assertEqual(f.plat(), "cool")
        self.assertNotIn("held", c.load_state(f.env))
        f.close()

    def test_lowering_the_power_profile_takes_the_bios_off_performance(self):
        f = Fake(platform="performance", ppd="performance", bios="UltraPerformance")
        c.save_state(f.env, {"mode": "performance", "bios_value": "UltraPerformance"})
        f.run(["powerprofilesctl", "set", "balanced"])
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(c.reconcile(f.env), "adopted:balanced")
        self.assertEqual(f.fwval(), "Optimized")
        self.assertEqual(c.load_state(f.env)["bios_value"], "Optimized")
        self.assertTrue(c.status(f.env)["restart"], "the BIOS change needs a restart to apply fully")
        f.close()

    def test_a_power_profile_change_never_raises_the_bios(self):
        f = Fake(platform="cool", ppd="balanced", bios="Cool")
        c.save_state(f.env, {"mode": "cool", "bios_value": "Cool"})
        f.run(["powerprofilesctl", "set", "performance"])
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(c.reconcile(f.env), "adopted:performance")
        self.assertEqual(f.fwval(), "Cool")
        f.close()

    def test_the_saved_bios_value_is_corrected_from_the_firmware(self):
        f = Fake(platform="cool", ppd="balanced", bios="Optimized")
        c.save_state(f.env, {"mode": "cool", "bios_value": "UltraPerformance"})
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            self.assertEqual(c.sync_bios(f.env), "Optimized")
        self.assertIn("really Optimized", err.getvalue())
        self.assertEqual(c.load_state(f.env)["bios_value"], "Optimized")
        self.assertEqual(f.fwval(), "Optimized", "reading never changes the firmware")
        f.close()

    def test_idle_without_a_saved_mode(self):
        f = Fake()
        self.assertEqual(c.reconcile(f.env), "")
        self.assertEqual(f.plat(), "quiet")
        f.close()

    def test_cooling_service_avoids_multi_user_ppd_ordering_cycle(self):
        unit = pathlib.Path(__file__).resolve().parents[5] / "etc/systemd/system/obuntu-cooling.service"
        lines = [l.strip() for l in unit.read_text().splitlines() if l.strip() and not l.strip().startswith("#")]
        self.assertIn("After=multi-user.target display-manager.target power-profiles-daemon.service", lines)
        self.assertIn("WantedBy=graphical.target", lines)
        self.assertNotIn("WantedBy=multi-user.target", lines)

    def test_thermal_step_throttles_cpu_boost_in_cool_mode_and_recovers(self):
        f = Fake(platform="cool", ppd="balanced")
        w(f.root, c.INTEL_MAX_PERF, "100")
        w(f.root, "/sys/class/thermal/thermal_zone0/type", "x86_pkg_temp")
        w(f.root, "/sys/class/thermal/thermal_zone0/temp", "88000")
        c.save_state(f.env, {"mode": "cool"})
        self.assertEqual(c.reconcile(f.env), "perf:90")
        self.assertEqual(c.cpu_perf_pct(f.env), 90)
        # Step down to floor 50 when staying hot
        for expected in (80, 70, 60, 50):
            self.assertEqual(c.reconcile(f.env), f"perf:{expected}")
        self.assertEqual(c.reconcile(f.env), "")
        # Cooling below 72 C recovers smoothly by +5%
        w(f.root, "/sys/class/thermal/thermal_zone0/temp", "68000")
        self.assertEqual(c.reconcile(f.env), "perf:55")
        # Switching to performance restores 100 immediately
        c.apply_root(f.env, "performance")
        self.assertEqual(c.cpu_perf_pct(f.env), 100)
        f.close()

    def test_daemon_exits_promptly_on_stop_event(self):
        f = Fake(platform="balanced", ppd="balanced")
        w(f.root, c.INTEL_MAX_PERF, "80")
        c.save_state(f.env, {"mode": "cool"})
        stop_event = threading.Event()
        t = threading.Thread(
            target=c.daemon,
            kwargs={"env": f.env, "interval": 30.0, "stop": stop_event.is_set, "stop_event": stop_event},
        )
        t.start()
        try:
            deadline = time.monotonic() + 2.0
            while f.plat() != "cool" and time.monotonic() < deadline:
                time.sleep(0.01)
            self.assertEqual(f.plat(), "cool")
            time.sleep(0.02)
            t0 = time.monotonic()
            stop_event.set()
            t.join(timeout=1.0)
            elapsed = time.monotonic() - t0
            self.assertFalse(t.is_alive())
            self.assertLess(elapsed, 0.5)
            self.assertEqual(c.cpu_perf_pct(f.env), 100)
        finally:
            stop_event.set()
            t.join(timeout=1.0)
            f.close()

    def test_daemon_exits_promptly_on_stop_callable_without_event(self):
        f = Fake(platform="balanced", ppd="balanced")
        c.save_state(f.env, {"mode": "cool"})
        done = False
        t = threading.Thread(target=c.daemon, kwargs={"env": f.env, "interval": 30.0, "stop": lambda: done})
        t.start()
        try:
            deadline = time.monotonic() + 2.0
            while f.plat() != "cool" and time.monotonic() < deadline:
                time.sleep(0.01)
            self.assertEqual(f.plat(), "cool")
            t0 = time.monotonic()
            done = True
            t.join(timeout=1.0)
            elapsed = time.monotonic() - t0
            self.assertFalse(t.is_alive())
            self.assertLess(elapsed, 0.5)
        finally:
            done = True
            t.join(timeout=1.0)
            f.close()

    def test_obuntu_cooling_daemon_exits_cleanly_on_sigterm(self):
        cli = pathlib.Path(__file__).resolve().parents[3] / "bin/obuntu-cooling"
        env = dict(os.environ, OBUNTU_COOLING_INTERVAL="30", PATH="")
        proc = subprocess.Popen(
            [sys.executable, str(cli), "daemon"],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            env=env,
        )
        try:
            sigterm_bit = 1 << (signal.SIGTERM - 1)
            deadline = time.monotonic() + 3.0
            caught = False
            while time.monotonic() < deadline and proc.poll() is None:
                try:
                    for line in pathlib.Path(f"/proc/{proc.pid}/status").read_text().splitlines():
                        if line.startswith("SigCgt:"):
                            caught = bool(int(line.split()[1], 16) & sigterm_bit)
                            break
                except OSError:
                    break
                if caught:
                    break
                time.sleep(0.01)
            self.assertTrue(caught, "obuntu-cooling daemon did not register SIGTERM handler in time")
            time.sleep(0.05)
            t0 = time.monotonic()
            proc.terminate()
            rc = proc.wait(timeout=2.0)
            elapsed = time.monotonic() - t0
            self.assertEqual(rc, 0)
            self.assertLess(elapsed, 1.0)
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait(timeout=2.0)
            if proc.stdout:
                proc.stdout.close()
            if proc.stderr:
                proc.stderr.close()


if __name__ == "__main__":
    unittest.main()
