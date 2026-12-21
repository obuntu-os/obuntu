"""Unit tests for companion.screen (Android scrcpy/DeX, wireless ADB validation, iOS uxplay, CLI)."""
from __future__ import annotations

import obuntu_testenv  # noqa: F401  # must be first: sandboxes HOME and XDG_RUNTIME_DIR

import json
import os
import pathlib
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

from companion import screen

ROOT = pathlib.Path(__file__).resolve().parents[6]
CLI = ROOT / "overlay" / "usr" / "local" / "bin" / "obuntu-phone"


class AndroidDetectionTests(unittest.TestCase):
    def test_parse_adb_usb_wireless_and_unauthorized(self):
        out = "\n".join([
            "* daemon not running; starting now at tcp:5037",
            "* daemon started successfully",
            "List of devices attached",
            "R58M123456A            device usb:1-2 product:beyond1ltexx model:SM_G973F device:beyond1 transport_id:1",
            "192.168.1.42:5555      device product:panther model:Pixel_7 device:panther transport_id:2",
            "100.64.0.12:38123      device product:husky model:Pixel_8_Pro device:husky transport_id:3",
            "R58M999999B            unauthorized usb:1-3 transport_id:4",
            "192.168.1.50:5555      offline transport_id:5",
            "",
        ])
        devs = screen.parse_adb_devices(out)
        self.assertEqual(len(devs), 5)

        usb = devs[0]
        self.assertEqual(usb["platform"], "android")
        self.assertEqual(usb["serial"], "R58M123456A")
        self.assertEqual(usb["model"], "SM G973F")
        self.assertEqual(usb["name"], "SM G973F")
        self.assertEqual(usb["transport"], "usb")
        self.assertEqual(usb["state"], "device")
        self.assertTrue(usb["connected"])
        self.assertTrue(usb["capabilities"]["control"])
        self.assertTrue(usb["capabilities"]["dex"])

        wifi = devs[1]
        self.assertEqual(wifi["transport"], "wireless")
        self.assertEqual(wifi["name"], "Pixel 7")
        self.assertTrue(wifi["connected"])

        ts = devs[2]
        self.assertEqual(ts["serial"], "100.64.0.12:38123")
        self.assertEqual(ts["transport"], "wireless")
        self.assertEqual(ts["name"], "Pixel 8 Pro")

        unauth = devs[3]
        self.assertEqual(unauth["state"], "unauthorized")
        self.assertFalse(unauth["connected"])

        off = devs[4]
        self.assertEqual(off["state"], "offline")
        self.assertFalse(off["connected"])

    def test_detect_devices_merges_saved_wireless_endpoints_without_duplicating(self):
        with tempfile.TemporaryDirectory() as td:
            cfg = pathlib.Path(td) / "phone-screen.json"
            screen.save_wireless_endpoint("192.168.1.42:5555", name="Desk Pixel", path=cfg)
            screen.save_wireless_endpoint("pixel.tail1234.ts.net:37123", name="Tailnet Phone", path=cfg)

            adb_out = (
                "List of devices attached\n"
                "192.168.1.42:5555 device product:panther model:Pixel_7 device:panther transport_id:2\n"
            )

            def fake_run(argv, timeout):
                if argv[:2] == ["adb", "devices"]:
                    return 0, adb_out, ""
                return 1, "", ""

            devs = screen.detect_devices(
                runner=fake_run,
                which=lambda c: "/usr/bin/" + c if c == "adb" else None,
                cfg_path=cfg,
            )
            self.assertEqual(len(devs), 2)
            by_s = {d["serial"]: d for d in devs}
            self.assertTrue(by_s["192.168.1.42:5555"]["connected"])
            self.assertTrue(by_s["192.168.1.42:5555"]["saved"])
            self.assertEqual(by_s["192.168.1.42:5555"]["name"], "Pixel 7")
            self.assertFalse(by_s["pixel.tail1234.ts.net:37123"]["connected"])
            self.assertTrue(by_s["pixel.tail1234.ts.net:37123"]["saved"])
            self.assertEqual(by_s["pixel.tail1234.ts.net:37123"]["state"], "saved")
            self.assertEqual(by_s["pixel.tail1234.ts.net:37123"]["name"], "Tailnet Phone")

    def test_detect_devices_handles_missing_tools_gracefully(self):
        with tempfile.TemporaryDirectory() as td:
            cfg = pathlib.Path(td) / "phone-screen.json"
            called = []

            def fail_run(argv, timeout):
                called.append(argv)
                return 127, "", "not found"

            devs = screen.detect_devices(runner=fail_run, which=lambda _: None, cfg_path=cfg)
            self.assertEqual(devs, [])
            self.assertEqual(called, [])


class ScrcpyCommandTests(unittest.TestCase):
    def test_normal_mirror_command(self):
        argv = screen.build_scrcpy_cmd(serial="R58M123456A", title="My Pixel")
        self.assertEqual(
            argv,
            ["scrcpy", "-s", "R58M123456A", "--window-title=My Pixel", "--stay-awake"],
        )

    def test_normal_mirror_options(self):
        argv = screen.build_scrcpy_cmd(stay_awake=False, turn_screen_off=True, audio=False)
        self.assertEqual(
            argv,
            ["scrcpy", "--window-title=Obuntu Phone", "--turn-screen-off", "--no-audio"],
        )

    def test_dex_desktop_mode_uses_new_display(self):
        argv = screen.build_scrcpy_cmd(
            serial="192.168.1.42:5555",
            dex=True,
            resolution="2560x1440",
            dpi=280,
        )
        self.assertEqual(
            argv,
            [
                "scrcpy",
                "-s",
                "192.168.1.42:5555",
                "--window-title=Obuntu Phone DeX",
                "--stay-awake",
                "--new-display=2560x1440/280",
            ],
        )

    def test_dex_default_resolution_and_dpi(self):
        argv = screen.build_scrcpy_cmd(dex=True)
        self.assertIn("--new-display=1920x1080/240", argv)
        self.assertIn("--window-title=Obuntu Phone DeX", argv)

    def test_rejects_bad_serial_resolution_and_dpi(self):
        for bad_serial in ("-s evil", "abc;id", "$(whoami)", "a b", "foo\nbar"):
            with self.subTest(serial=bad_serial):
                with self.assertRaises(ValueError):
                    screen.build_scrcpy_cmd(serial=bad_serial)
        for bad_res in ("1920", "100x100", "99999x1080", "1920x1080;id", "abcxdef"):
            with self.subTest(resolution=bad_res):
                with self.assertRaises(ValueError):
                    screen.build_scrcpy_cmd(dex=True, resolution=bad_res)
        for bad_dpi in (0, 50, 1000, "abc", True):
            with self.subTest(dpi=bad_dpi):
                with self.assertRaises(ValueError):
                    screen.build_scrcpy_cmd(dex=True, dpi=bad_dpi)  # type: ignore[arg-type]

    def test_scrcpy_env_sets_wayland_when_wayland_display_present(self):
        env_w = screen.scrcpy_env({"WAYLAND_DISPLAY": "wayland-1", "PATH": "/usr/bin"})
        self.assertEqual(env_w["SDL_VIDEODRIVER"], "wayland")

        env_nw = screen.scrcpy_env({"PATH": "/usr/bin"})
        self.assertNotIn("SDL_VIDEODRIVER", env_nw)


class WirelessAdbSecurityTests(unittest.TestCase):
    def test_accepts_private_tailscale_and_ts_net_targets(self):
        valid = [
            ("192.168.1.42:5555", "192.168.1.42:5555"),
            ("10.0.0.5:37123", "10.0.0.5:37123"),
            ("172.16.10.2:41234", "172.16.10.2:41234"),
            ("100.64.0.12:38123", "100.64.0.12:38123"),
            ("100.120.4.9:5555", "100.120.4.9:5555"),
            ("[fd7a:115c:a1e0::1]:5555", "[fd7a:115c:a1e0::1]:5555"),
            ("Pixel-Phone.Tail1234.ts.net:41111", "pixel-phone.tail1234.ts.net:41111"),
        ]
        for raw, expected in valid:
            with self.subTest(target=raw):
                self.assertEqual(screen.validate_wireless_host(raw), expected)

    def test_refuses_public_loopback_and_shell_injected_targets(self):
        rejected = [
            "8.8.8.8:5555",
            "1.1.1.1:37123",
            "203.0.113.10:5555",
            "[2606:4700::1111]:5555",
            "127.0.0.1:5555",
            "[::1]:5555",
            "0.0.0.0:5555",
            "224.0.0.1:5555",
            "evil.com:5555",
            "phone.ts.net.evil.com:5555",
            "ts.net:5555",
            "192.168.1.42",
            "192.168.1.42:0",
            "192.168.1.42:70000",
            "192.168.1.42:abc",
            "192.168.1.42:5555;id",
            "192.168.1.42:5555$(whoami)",
            "192.168.1.42:5555`id`",
            "-s 192.168.1.42:5555",
            "192.168.1.42:5555\nid",
            "",
        ]
        for bad in rejected:
            with self.subTest(target=bad):
                with self.assertRaises(ValueError):
                    screen.validate_wireless_host(bad)

    def test_pair_wireless_adb_passes_safe_argv_and_rejects_bad_code(self):
        seen = []

        def fake_run(argv, timeout):
            seen.append(argv)
            return 0, "Successfully paired to 100.64.0.12:37123 [guid=abc]", ""

        res = screen.pair_wireless_adb(
            "100.64.0.12:37123",
            "482910",
            runner=fake_run,
            which=lambda c: "/usr/bin/adb" if c == "adb" else None,
        )
        self.assertTrue(res["ok"])
        self.assertEqual(seen, [["adb", "pair", "100.64.0.12:37123", "482910"]])
        self.assertNotIn("482910", json.dumps(res))

        for bad_code in ("", "123", "abcdef", "123456;id", "$(id)", "12 3456"):
            with self.subTest(code=bad_code):
                with self.assertRaises(ValueError):
                    screen.pair_wireless_adb("100.64.0.12:37123", bad_code, runner=fake_run, which=lambda _: "/usr/bin/adb")

        with self.assertRaises(ValueError):
            screen.pair_wireless_adb("8.8.8.8:37123", "482910", runner=fake_run, which=lambda _: "/usr/bin/adb")

    def test_connect_wireless_adb_persists_endpoint_and_catches_rc0_failure(self):
        with tempfile.TemporaryDirectory() as td:
            cfg = pathlib.Path(td) / "phone-screen.json"

            # adb connect often exits 0 even when failing to connect
            res_fail = screen.connect_wireless_adb(
                "192.168.1.42:5555",
                runner=lambda argv, timeout: (0, "failed to connect to 192.168.1.42:5555", ""),
                which=lambda c: "/usr/bin/adb" if c == "adb" else None,
                cfg_path=cfg,
            )
            self.assertFalse(res_fail["ok"])
            self.assertFalse(cfg.exists())

            seen = []

            def ok_run(argv, timeout):
                seen.append(argv)
                return 0, "connected to 192.168.1.42:5555", ""

            res_ok = screen.connect_wireless_adb(
                "192.168.1.42:5555",
                name="Work Android",
                runner=ok_run,
                which=lambda c: "/usr/bin/adb" if c == "adb" else None,
                cfg_path=cfg,
            )
            self.assertTrue(res_ok["ok"])
            self.assertEqual(seen, [["adb", "connect", "192.168.1.42:5555"]])
            self.assertTrue(cfg.is_file())
            self.assertEqual(stat.S_IMODE(cfg.stat().st_mode), 0o600)
            loaded = screen.load_screen_config(cfg)
            self.assertEqual(loaded["wireless_endpoints"][0]["host_port"], "192.168.1.42:5555")
            self.assertEqual(loaded["wireless_endpoints"][0]["name"], "Work Android")

    def test_missing_adb_returns_structured_error(self):
        res_p = screen.pair_wireless_adb("192.168.1.42:37123", "123456", which=lambda _: None)
        self.assertFalse(res_p["ok"])
        self.assertEqual(res_p["missing_tools"], ["adb"])

        res_c = screen.connect_wireless_adb("192.168.1.42:5555", which=lambda _: None)
        self.assertFalse(res_c["ok"])
        self.assertEqual(res_c["missing_tools"], ["adb"])


class IosDiscoveryAndUxplayTests(unittest.TestCase):
    def test_detect_ios_devices_with_ideviceinfo(self):
        with tempfile.TemporaryDirectory() as td:
            cfg = pathlib.Path(td) / "phone-screen.json"

            def fake_run(argv, timeout):
                if argv == ["idevice_id", "-l"]:
                    return 0, "00008110-001A2B3C4D5E6F78\n00008110-001A2B3C4D5E6F78\n", ""
                if argv == ["ideviceinfo", "-u", "00008110-001A2B3C4D5E6F78", "-k", "DeviceName"]:
                    return 0, "Test iPhone\n", ""
                if argv == ["ideviceinfo", "-u", "00008110-001A2B3C4D5E6F78", "-k", "ProductType"]:
                    return 0, "iPhone16,2\n", ""
                return 1, "", ""

            devs = screen.detect_devices(
                runner=fake_run,
                which=lambda c: "/usr/bin/" + c if c in ("idevice_id", "ideviceinfo") else None,
                cfg_path=cfg,
            )
            self.assertEqual(len(devs), 1)
            d = devs[0]
            self.assertEqual(d["platform"], "ios")
            self.assertEqual(d["serial"], "00008110-001A2B3C4D5E6F78")
            self.assertEqual(d["name"], "Test iPhone")
            self.assertEqual(d["model"], "iPhone16,2")
            self.assertEqual(d["transport"], "usb")
            self.assertTrue(d["connected"])
            self.assertFalse(d["capabilities"]["control"])
            self.assertTrue(d["capabilities"]["mirror"])
            self.assertTrue(d["capabilities"]["audio"])

    def test_build_uxplay_cmd_default_custom_and_fullscreen(self):
        self.assertEqual(screen.build_uxplay_cmd(), ["uxplay", "-n", "Obuntu"])
        self.assertEqual(screen.build_uxplay_cmd(name="Living Room", fullscreen=True), ["uxplay", "-n", "Living Room", "-fs"])

        for bad in ("-fs", "bad;id", "$(whoami)", "line1\nline2"):
            with self.subTest(name=bad):
                with self.assertRaises(ValueError):
                    screen.build_uxplay_cmd(name=bad)


class SessionLifecycleAndInstallTests(unittest.TestCase):
    def test_start_status_stop_and_stale_cleanup(self):
        with tempfile.TemporaryDirectory() as td:
            st_file = pathlib.Path(td) / "screen.json"
            cfg_file = pathlib.Path(td) / "phone-screen.json"
            alive = {4242: True}
            spawned = []
            killed = []

            def fake_spawn(argv, env):
                spawned.append((argv, env))
                return 4242

            def fake_kill(pid):
                killed.append(pid)
                alive[pid] = False

            res = screen.start_android(
                serial="R58M123456A",
                dex=True,
                spawner=fake_spawn,
                which=lambda c: "/usr/bin/" + c if c in ("scrcpy", "adb") else None,
                st_path=st_file,
                is_alive=lambda pid: alive.get(pid, False),
                killer=fake_kill,
                base_env={"WAYLAND_DISPLAY": "wayland-1"},
            )
            self.assertTrue(res["ok"])
            self.assertEqual(res["session"]["pid"], 4242)
            self.assertEqual(res["session"]["mode"], "dex")
            self.assertIn("--new-display=1920x1080/240", spawned[0][0])
            self.assertEqual(spawned[0][1]["SDL_VIDEODRIVER"], "wayland")
            self.assertTrue(st_file.is_file())
            self.assertEqual(stat.S_IMODE(st_file.stat().st_mode), 0o600)

            st = screen.status(
                runner=lambda a, t: (0, "", ""),
                which=lambda c: "/usr/bin/" + c if c in ("scrcpy", "adb") else None,
                cfg_path=cfg_file,
                st_path=st_file,
                is_alive=lambda pid: alive.get(pid, False),
            )
            self.assertTrue(st["active"])
            self.assertEqual(st["session"]["pid"], 4242)
            self.assertTrue(st["tools"]["android_ready"])
            self.assertFalse(st["tools"]["ios_ready"])
            self.assertFalse(st["capabilities"]["ios"]["control"])
            self.assertTrue(st["capabilities"]["ios"]["mirror"])
            self.assertTrue(st["capabilities"]["ios"]["audio"])

            stop_res = screen.stop(
                st_path=st_file,
                is_alive=lambda pid: alive.get(pid, False),
                killer=fake_kill,
            )
            self.assertTrue(stop_res["ok"])
            self.assertTrue(stop_res["stopped"])
            self.assertEqual(killed, [4242])
            self.assertFalse(st_file.exists())

            # Idempotent stop when nothing is running
            stop_again = screen.stop(st_path=st_file, is_alive=lambda pid: False, killer=fake_kill)
            self.assertTrue(stop_again["ok"])
            self.assertFalse(stop_again["stopped"])

            # Stale session file cleaned up automatically on read_session
            st_file.write_text(json.dumps({"pid": 99999, "mode": "mirror", "platform": "android"}))
            self.assertIsNone(screen.read_session(path=st_file, is_alive=lambda pid: False))
            self.assertFalse(st_file.exists())

    def test_start_ios_session_and_missing_tool_handling(self):
        with tempfile.TemporaryDirectory() as td:
            st_file = pathlib.Path(td) / "screen.json"

            missing_android = screen.start_android(which=lambda _: None, st_path=st_file)
            self.assertFalse(missing_android["ok"])
            self.assertEqual(missing_android["missing_tools"], ["scrcpy"])

            missing_ios = screen.start_ios(which=lambda _: None, st_path=st_file)
            self.assertFalse(missing_ios["ok"])
            self.assertEqual(missing_ios["missing_tools"], ["uxplay"])

            spawned = []
            res = screen.start_ios(
                name="Obuntu Desk",
                fullscreen=True,
                spawner=lambda argv, env: (spawned.append((argv, env)), 5151)[1],
                which=lambda c: "/usr/bin/uxplay" if c == "uxplay" else None,
                st_path=st_file,
                is_alive=lambda pid: pid == 5151,
                base_env={"WAYLAND_DISPLAY": "wayland-1"},
            )
            self.assertTrue(res["ok"])
            self.assertEqual(res["session"]["mode"], "ios")
            self.assertEqual(spawned[0][0], ["uxplay", "-n", "Obuntu Desk", "-fs"])
            self.assertEqual(spawned[0][1]["GDK_BACKEND"], "wayland")
            self.assertFalse(res["capabilities"]["control"])
            self.assertTrue(res["capabilities"]["mirror"])
            self.assertTrue(res["capabilities"]["audio"])

    def test_build_install_cmd_and_install_tools(self):
        self.assertEqual(
            screen.build_install_cmd("android", euid=1000),
            ["pkexec", "apt-get", "install", "-y", "scrcpy", "adb"],
        )
        self.assertEqual(
            screen.build_install_cmd("ios", euid=1000),
            ["pkexec", "apt-get", "install", "-y", "uxplay", "libimobiledevice-utils"],
        )
        self.assertEqual(
            screen.build_install_cmd("all", euid=1000),
            ["pkexec", "apt-get", "install", "-y", "scrcpy", "adb", "uxplay", "libimobiledevice-utils"],
        )
        self.assertEqual(
            screen.build_install_cmd("android", euid=0),
            ["apt-get", "install", "-y", "scrcpy", "adb"],
        )
        with self.assertRaises(ValueError):
            screen.build_install_cmd("windows", euid=1000)

        seen = []
        res = screen.install_tools(
            "android",
            runner=lambda argv, timeout: (seen.append(argv), (0, "ok", ""))[1],
            euid=1000,
        )
        self.assertTrue(res["ok"])
        self.assertEqual(seen, [["pkexec", "apt-get", "install", "-y", "scrcpy", "adb"]])


class CliIntegrationTests(unittest.TestCase):
    def _run_cli(self, *args: str, extra_env: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
        env = dict(os.environ)
        env["OBUNTU_LIB"] = str(ROOT / "overlay" / "usr" / "local" / "lib" / "obuntu")
        env["OBUNTU_PHONE_NO_SYSTEMD"] = "1"
        if extra_env:
            env.update(extra_env)
        return subprocess.run([sys.executable, str(CLI), *args], capture_output=True, text=True, env=env, timeout=10)

    def test_status_json_includes_screen_summary(self):
        p = self._run_cli("status", "--json")
        self.assertEqual(p.returncode, 0, p.stderr)
        data = json.loads(p.stdout)
        self.assertIn("screen", data)
        scr = data["screen"]
        self.assertIn("active", scr)
        self.assertIn("tools", scr)
        self.assertIn("devices", scr)
        self.assertIn("capabilities", scr)
        self.assertFalse(scr["capabilities"]["ios"]["control"])
        self.assertTrue(scr["capabilities"]["ios"]["mirror"])
        self.assertTrue(scr["capabilities"]["android"]["dex"])

    def test_screen_cli_subcommands(self):
        p = self._run_cli("screen", "status", "--json")
        self.assertEqual(p.returncode, 0, p.stderr)
        st = json.loads(p.stdout)
        self.assertFalse(st["active"])

        p_dev = self._run_cli("screen", "devices", "--json")
        self.assertEqual(p_dev.returncode, 0, p_dev.stderr)
        self.assertIsInstance(json.loads(p_dev.stdout), list)

        # Public IP refused with exit 2
        p_pub = self._run_cli("screen", "pair", "--host", "8.8.8.8:37123", "--code", "123456", "--json")
        self.assertEqual(p_pub.returncode, 2)
        self.assertFalse(json.loads(p_pub.stdout)["ok"])

        p_con = self._run_cli("screen", "connect", "--host", "evil.com:5555", "--json")
        self.assertEqual(p_con.returncode, 2)
        self.assertFalse(json.loads(p_con.stdout)["ok"])

        # Missing tools exit 3 cleanly when PATH hides scrcpy/uxplay
        p_miss = self._run_cli("screen", "dex", "--json", extra_env={"PATH": "/nonexistent"})
        self.assertEqual(p_miss.returncode, 3)
        body = json.loads(p_miss.stdout)
        self.assertFalse(body["ok"])
        self.assertEqual(body["missing_tools"], ["scrcpy"])

        p_ios_miss = self._run_cli("screen", "ios", "--json", extra_env={"PATH": "/nonexistent"})
        self.assertEqual(p_ios_miss.returncode, 3)
        self.assertEqual(json.loads(p_ios_miss.stdout)["missing_tools"], ["uxplay"])

        p_stop = self._run_cli("screen", "stop", "--json")
        self.assertEqual(p_stop.returncode, 0)
        self.assertTrue(json.loads(p_stop.stdout)["ok"])


if __name__ == "__main__":
    unittest.main()
