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

    def test_thermal_step_slows_a_hot_cpu_in_every_mode_and_recovers(self):
        for mode in c.MODES:
            f = Fake(platform=mode)
            zone = "/sys/class/thermal/thermal_zone0/temp"
            pct = lambda: int((f.root / c.INTEL_MAX_PERF.lstrip("/")).read_text())
            t = c.THERMAL_TARGETS[mode]
            self.assertLess(t["hot"], c.HW_LIMIT_C)                 # software acts before the hardware has to
            w(f.root, c.INTEL_MAX_PERF, str(t["cap"]))
            w(f.root, zone, "87000")
            for _ in range(12):
                c.thermal_step(f.env, mode)
            self.assertEqual(pct(), t["floor"], mode)
            w(f.root, zone, "60000")
            self.assertEqual(c.thermal_step(f.env, mode, raise_ok=False), "")   # the quick look never speeds up
            for _ in range(20):
                c.thermal_step(f.env, mode)
            self.assertEqual(pct(), t["cap"], mode)
            f.close()

    def _intel(self, f, offset="0", crit="100000"):
        w(f.root, "/sys/class/hwmon/hwmon7/name", "coretemp")
        w(f.root, "/sys/class/hwmon/hwmon7/temp1_label", "Package id 0")
        w(f.root, "/sys/class/hwmon/hwmon7/temp1_crit", crit)
        return w(f.root, c.PCI + "/0000:00:04.0/tcc_offset_degree_celsius", offset)

    def test_the_cpus_own_limit_is_held_and_restored_after_a_reset(self):
        f = Fake()
        tcc = self._intel(f)
        with contextlib.redirect_stderr(io.StringIO()):
            c.reconcile(f.env)
            self.assertEqual(tcc.read_text().strip(), "12")
            self.assertEqual(c.status(f.env)["limit"], 90)
            tcc.write_text("0\n")                                   # sleep or a restart
            c.reconcile(f.env)
        self.assertEqual(tcc.read_text().strip(), "12")
        tcc.write_text("20\n")                                      # someone wants it cooler: leave it
        self.assertFalse(c.keep_limit(f.env))
        self.assertEqual(tcc.read_text().strip(), "20")
        f.close()

    def test_no_promise_and_no_write_without_a_known_limit(self):
        f = Fake()
        self.assertFalse(c.keep_limit(f.env))
        self.assertIsNone(c.status(f.env)["limit"])
        tcc = self._intel(f, crit="0")
        self.assertFalse(c.keep_limit(f.env))
        self.assertEqual(tcc.read_text().strip(), "0")
        f.close()

    def test_rapl_fallback_when_tcc_is_bios_locked(self):
        f = Fake()
        tcc = self._intel(f, offset="0", crit="100000")
        for rel, pl1, pl2 in ((c.RAPL_DOMAINS[0], "200000000", "157000000"),
                              (c.RAPL_DOMAINS[1], "72000000", "157000000")):
            w(f.root, rel + "/constraint_0_max_power_uw", "55000000")
            w(f.root, rel + "/constraint_0_power_limit_uw", pl1)
            w(f.root, rel + "/constraint_1_power_limit_uw", pl2)
        real_write = c._write
        c._write = lambda p, v: False if p == tcc else real_write(p, v)  # BIOS-locked TCC offset (EPERM)
        try:
            self.assertIsNone(c.status(f.env)["limit"])
            err = io.StringIO()
            with contextlib.redirect_stderr(err):
                self.assertTrue(c.keep_limit(f.env))
            self.assertIn("locked by BIOS", err.getvalue())
            self.assertEqual(c.status(f.env)["limit"], 90)
            for rel in c.RAPL_DOMAINS:
                self.assertEqual(int((f.root / (rel + "/constraint_0_power_limit_uw").lstrip("/")).read_text()), 45_100_000)
                self.assertEqual(int((f.root / (rel + "/constraint_1_power_limit_uw").lstrip("/")).read_text()), 55_000_000)
            # Never raises an already-lower limit (e.g. battery / Quiet cap at 28 W)
            w(f.root, c.RAPL_DOMAINS[0] + "/constraint_0_power_limit_uw", "28000000")
            self.assertFalse(c.keep_limit(f.env))
            self.assertEqual(int((f.root / (c.RAPL_DOMAINS[0] + "/constraint_0_power_limit_uw").lstrip("/")).read_text()), 28_000_000)
        finally:
            c._write = real_write
            f.close()

    def test_rapl_untouched_when_tcc_limit_works(self):
        f = Fake()
        tcc = self._intel(f, offset="0", crit="100000")
        w(f.root, c.RAPL_DOMAINS[0] + "/constraint_0_max_power_uw", "55000000")
        w(f.root, c.RAPL_DOMAINS[0] + "/constraint_0_power_limit_uw", "200000000")
        w(f.root, c.RAPL_DOMAINS[0] + "/constraint_1_power_limit_uw", "157000000")
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertTrue(c.keep_limit(f.env))
        self.assertEqual(tcc.read_text().strip(), "12")
        self.assertEqual(int((f.root / (c.RAPL_DOMAINS[0] + "/constraint_0_power_limit_uw").lstrip("/")).read_text()), 200_000_000)
        f.close()

    def test_power_mode_and_fan_mode_are_separate(self):
        f = Fake(platform="cool", ppd="balanced")
        real = f.env.runner
        driver = {"PlatformDriver": {"type": "s", "data": "placeholder"}}
        f.env.runner = lambda a: (0, json.dumps({"data": [driver]}), "") if a[-1] == "Profiles" else real(a)
        c.save_state(f.env, {"mode": "cool"})
        f.ppd = "power-saver"
        w(f.root, c.PLATFORM, "quiet")
        self.assertEqual(c.reconcile(f.env), "reapplied")
        self.assertEqual((f.plat(), c.load_state(f.env)["mode"]), ("cool", "cool"))
        self.assertTrue(c.status(f.env)["separate"])
        driver["PlatformDriver"]["data"] = "platform_profile"
        self.assertFalse(c.status(f.env)["separate"])
        f.close()

    def test_cool_is_the_start_until_someone_chooses(self):
        for sep, want in ((True, "cool"), (False, "balanced")):
            f = Fake(platform="balanced", ppd="balanced")
            real = f.env.runner
            f.env.runner = lambda a: (0, json.dumps({"data": []}), "") if sep and a[-1] == "Profiles" else real(a)
            with contextlib.redirect_stderr(io.StringIO()):
                c.reconcile(f.env)
            self.assertEqual(f.plat(), want)
            self.assertEqual(f.fwval(), "Quiet")                    # the BIOS only changes when a person chooses
            f.close()

    def test_ppd_starts_without_the_fans_only_where_it_can(self):
        sh = pathlib.Path(__file__).resolve().parent.parent / "sh/power-profiles-start.sh"
        with tempfile.TemporaryDirectory() as t:
            run = lambda: subprocess.run(["sh", str(sh)], env={"PATH": os.environ["PATH"], "OBUNTU_SYSROOT": t}, capture_output=True, text=True).stdout
            self.assertNotIn("--block", run())
            w(t, "/sys/devices/system/cpu/cpu0/cpufreq/scaling_driver", "intel_pstate")
            w(t, c.PLATFORM, "cool")
            self.assertNotIn("--block", run())                      # Obuntu's cooling is switched off
            w(t, "/etc/systemd/system/graphical.target.wants/obuntu-cooling.service", "")
            self.assertIn("--block-driver=platform_profile", run())
            w(t, "/sys/devices/system/cpu/cpu0/cpufreq/scaling_driver", "acpi-cpufreq")
            self.assertNotIn("--block", run())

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
