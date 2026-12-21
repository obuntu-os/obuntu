"""Unit tests for Obuntu Exposé & Mission Control (desktop.expose + obuntu-expose CLI).

Run: cd overlay/usr/local/lib/obuntu && python3 -m unittest -v desktop.expose_tests
"""
from __future__ import annotations

import pathlib as _pl  # noqa: E402
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import os
import pathlib
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest

LIB = pathlib.Path(__file__).resolve().parents[1]
ROOT = LIB.parents[4]
BIN = ROOT / "overlay/usr/local/bin/obuntu-expose"
HYPR = ROOT / "overlay/usr/share/obuntu/hypr"

sys.path.insert(0, str(LIB))
from desktop import expose  # noqa: E402


class ExposeConfigTests(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="obuntu-expose-test-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.old_env = {
            k: os.environ.get(k)
            for k in ("HOME", "XDG_CONFIG_HOME", "WAYLAND_DISPLAY", "OBUNTU_LOCK_CHECK_CMD")
        }
        os.environ["HOME"] = str(self.tmp)
        os.environ["XDG_CONFIG_HOME"] = str(self.tmp / "config")
        os.environ.pop("WAYLAND_DISPLAY", None)
        os.environ["OBUNTU_LOCK_CHECK_CMD"] = "false"
        self.addCleanup(self._restore_env)

    def _restore_env(self):
        for k, v in self.old_env.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v

    def test_defaults_when_missing(self):
        cfg = expose.load_config()
        self.assertEqual(cfg, expose.DEFAULTS)
        self.assertTrue(cfg["livePreviews"])
        self.assertTrue(cfg["workspaceStrip"])
        self.assertEqual(cfg["defaultScope"], "all")
        self.assertTrue(cfg["showCloseButton"])
        self.assertEqual(cfg["hotCornerDelayMs"], 120)
        self.assertTrue(cfg["disableHotCornersInFullscreen"])
        self.assertEqual(
            cfg["hotCorners"],
            {"topLeft": "all", "topRight": "off", "bottomLeft": "off", "bottomRight": "off"},
        )

    def test_atomic_save_and_corrupt_recovery(self):
        p = expose.config_path()
        saved = expose.set_setting("hotCornerDelayMs", 250)
        self.assertEqual(saved["hotCornerDelayMs"], 250)
        self.assertTrue(p.is_file())
        self.assertEqual(stat.S_IMODE(p.stat().st_mode), 0o644)
        # No leftover temporary files
        leftovers = list(p.parent.glob(".expose-*.tmp"))
        self.assertEqual(leftovers, [])
        self.assertEqual(expose.load_config()["hotCornerDelayMs"], 250)

        # Corrupt JSON falls back cleanly to defaults
        p.write_text("{not valid json", encoding="utf-8")
        self.assertEqual(expose.load_config(), expose.DEFAULTS)

        # Partial JSON preserves valid fields and repairs invalid ones
        p.write_text(
            json.dumps({
                "livePreviews": False,
                "defaultScope": "invalid",
                "hotCornerDelayMs": 99999,
                "hotCorners": {"topLeft": "desktop", "topRight": "bogus"},
            }),
            encoding="utf-8",
        )
        norm = expose.load_config()
        self.assertFalse(norm["livePreviews"])
        self.assertEqual(norm["defaultScope"], "all")
        self.assertEqual(norm["hotCornerDelayMs"], 120)
        self.assertEqual(norm["hotCorners"]["topLeft"], "desktop")
        self.assertEqual(norm["hotCorners"]["topRight"], "off")

    def test_setting_validation(self):
        self.assertFalse(expose.set_setting("livePreviews", "false")["livePreviews"])
        self.assertTrue(expose.set_setting("livePreviews", "toggle")["livePreviews"])
        self.assertFalse(expose.set_setting("workspaceStrip", "off")["workspaceStrip"])
        self.assertFalse(expose.set_setting("showCloseButton", "0")["showCloseButton"])
        self.assertFalse(expose.set_setting("disableHotCornersInFullscreen", "no")["disableHotCornersInFullscreen"])
        self.assertEqual(expose.set_setting("defaultScope", "workspace")["defaultScope"], "workspace")
        self.assertEqual(expose.set_setting("defaultScope", "all")["defaultScope"], "all")
        self.assertEqual(expose.set_setting("hotCornerDelayMs", "0")["hotCornerDelayMs"], 0)
        self.assertEqual(expose.set_setting("hotCornerDelayMs", "1000")["hotCornerDelayMs"], 1000)

        for key, bad in [
            ("unknownKey", "true"),
            ("livePreviews", "maybe"),
            ("defaultScope", "app"),
            ("hotCornerDelayMs", "-1"),
            ("hotCornerDelayMs", "1001"),
            ("hotCornerDelayMs", "12.5"),
            ("hotCornerDelayMs", True),
            ("hotCornerDelayMs", "fast"),
        ]:
            with self.assertRaises(ValueError, msg=f"{key}={bad!r} should fail"):
                expose.set_setting(key, bad)

    def test_corner_validation(self):
        for action in expose.CORNER_ACTIONS:
            cfg = expose.set_corner("topRight", action)
            self.assertEqual(cfg["hotCorners"]["topRight"], action)

        with self.assertRaises(ValueError):
            expose.set_corner("middleLeft", "all")
        with self.assertRaises(ValueError):
            expose.set_corner("topLeft", "reboot")


class ExposeGuardsAndDispatchTests(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="obuntu-expose-guard-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.cfg_path = self.tmp / "expose.json"
        self.calls: list[list[str]] = []

    def _fake_runner(self, cmd: list[str]) -> subprocess.CompletedProcess[str]:
        self.calls.append(list(cmd))
        return subprocess.CompletedProcess(cmd, 0, "", "")

    def test_dispatch_mode_refuses_when_locked(self):
        for mode in ("toggle", "all", "app"):
            res = expose.dispatch_mode(mode, lock_check=lambda: True, runner=self._fake_runner)
            self.assertFalse(res["dispatched"])
            self.assertEqual(res["reason"], "locked")
        self.assertEqual(self.calls, [])

        # Closing is always allowed even if locked
        res = expose.dispatch_mode("close", lock_check=lambda: True, runner=self._fake_runner)
        self.assertTrue(res["dispatched"])
        self.assertEqual(len(self.calls), 1)
        self.assertEqual(self.calls[0][-2:], ["expose", "close"])

    def test_dispatch_mode_unlocked(self):
        res = expose.dispatch_mode("all", lock_check=lambda: False, runner=self._fake_runner)
        self.assertTrue(res["dispatched"])
        self.assertEqual(self.calls[0][-2:], ["expose", "all"])

        with self.assertRaises(ValueError):
            expose.dispatch_mode("bogus", lock_check=lambda: False, runner=self._fake_runner)

    def test_hot_corner_locked_and_fullscreen_guards(self):
        # Default topLeft is "all", disableHotCornersInFullscreen is True
        res_locked = expose.trigger_corner(
            "topLeft",
            path=self.cfg_path,
            lock_check=lambda: True,
            fullscreen_check=lambda: False,
            runner=self._fake_runner,
        )
        self.assertFalse(res_locked["triggered"])
        self.assertEqual(res_locked["reason"], "locked")
        self.assertEqual(self.calls, [])

        res_fs = expose.trigger_corner(
            "topLeft",
            path=self.cfg_path,
            lock_check=lambda: False,
            fullscreen_check=lambda: True,
            runner=self._fake_runner,
        )
        self.assertFalse(res_fs["triggered"])
        self.assertEqual(res_fs["reason"], "fullscreen")
        self.assertEqual(self.calls, [])

        # Disable fullscreen suppression -> triggers even when fullscreen
        expose.set_setting("disableHotCornersInFullscreen", False, path=self.cfg_path)
        res_ok = expose.trigger_corner(
            "topLeft",
            path=self.cfg_path,
            lock_check=lambda: False,
            fullscreen_check=lambda: True,
            runner=self._fake_runner,
        )
        self.assertTrue(res_ok["triggered"])
        self.assertEqual(res_ok["action"], "all")
        self.assertEqual(self.calls[0][-2:], ["expose", "all"])

        # Off corner is a no-op
        res_off = expose.trigger_corner(
            "bottomRight",
            path=self.cfg_path,
            lock_check=lambda: False,
            fullscreen_check=lambda: False,
            runner=self._fake_runner,
        )
        self.assertFalse(res_off["triggered"])
        self.assertEqual(res_off["reason"], "off")

    def test_is_active_window_fullscreen_detection(self):
        self.assertFalse(expose.is_active_window_fullscreen(hypr_fn=lambda: None))
        self.assertFalse(expose.is_active_window_fullscreen(hypr_fn=lambda: {"fullscreen": 0, "fullscreenClient": 0}))
        self.assertTrue(expose.is_active_window_fullscreen(hypr_fn=lambda: {"fullscreen": 1}))
        self.assertTrue(expose.is_active_window_fullscreen(hypr_fn=lambda: {"fullscreen": 2}))
        self.assertTrue(expose.is_active_window_fullscreen(hypr_fn=lambda: {"fullscreen": True}))
        self.assertTrue(expose.is_active_window_fullscreen(hypr_fn=lambda: {"fullscreen": 0, "fullscreenClient": 2}))

    def test_all_corner_actions_commands(self):
        expected = {
            "all": lambda c: c[-2:] == ["expose", "all"],
            "app": lambda c: c[-2:] == ["expose", "app"],
            "desktop": lambda c: c == ["obuntu-window", "desktop"],
            "apps": lambda c: c == ["obuntu-menu", "grid"],
            "notifications": lambda c: c == ["obuntu-notify-ctl", "center"],
            "lock": lambda c: c[:2] == ["sh", "-c"] and "hyprlock" in c[2],
        }
        for action, pred in expected.items():
            expose.set_corner("bottomLeft", action, path=self.cfg_path)
            self.calls.clear()
            res = expose.trigger_corner(
                "bottomLeft",
                path=self.cfg_path,
                lock_check=lambda: False,
                fullscreen_check=lambda: False,
                runner=self._fake_runner,
            )
            self.assertTrue(res["triggered"], f"action {action} should trigger")
            self.assertEqual(len(self.calls), 1)
            self.assertTrue(pred(self.calls[0]), f"unexpected cmd for {action}: {self.calls[0]}")

    def test_settings_form_spec_and_apply(self):
        cfg = expose.load_config(self.cfg_path)
        spec = expose.build_settings_form_spec(cfg)
        self.assertEqual(spec["title"], "Exposé & Hot Corners")
        field_ids = [f["id"] for f in spec["fields"]]
        for req in (
            "livePreviews", "workspaceStrip", "defaultScope", "showCloseButton",
            "hotCornerDelayMs", "disableHotCornersInFullscreen",
            "corner_topLeft", "corner_topRight", "corner_bottomLeft", "corner_bottomRight",
        ):
            self.assertIn(req, field_ids)

        updated = expose.apply_settings_form_values(
            {
                "livePreviews": False,
                "workspaceStrip": True,
                "defaultScope": "workspace",
                "showCloseButton": False,
                "hotCornerDelayMs": "300",
                "disableHotCornersInFullscreen": False,
                "corner_topLeft": "app",
                "corner_topRight": "notifications",
                "corner_bottomLeft": "desktop",
                "corner_bottomRight": "lock",
            },
            path=self.cfg_path,
        )
        self.assertFalse(updated["livePreviews"])
        self.assertEqual(updated["defaultScope"], "workspace")
        self.assertEqual(updated["hotCornerDelayMs"], 300)
        self.assertEqual(updated["hotCorners"]["topRight"], "notifications")
        self.assertEqual(updated["hotCorners"]["bottomRight"], "lock")


class ExposeCliAndWiringTests(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="obuntu-expose-cli-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)

    def _run_cli(self, *args: str, locked: bool = False) -> subprocess.CompletedProcess[str]:
        env = dict(os.environ)
        env["HOME"] = str(self.tmp)
        env["XDG_CONFIG_HOME"] = str(self.tmp / "config")
        env.pop("WAYLAND_DISPLAY", None)
        env["OBUNTU_LOCK_CHECK_CMD"] = "true" if locked else "false"
        return subprocess.run(
            [str(BIN), *args],
            capture_output=True,
            text=True,
            env=env,
            check=False,
        )

    def test_cli_status_set_corner_and_guards(self):
        self.assertTrue(os.access(BIN, os.X_OK), "obuntu-expose must be executable")

        r = self._run_cli("status", "--json")
        self.assertEqual(r.returncode, 0, r.stderr)
        data = json.loads(r.stdout)
        self.assertFalse(data["active"])
        self.assertEqual(data["config"]["defaultScope"], "all")

        r_txt = self._run_cli("status")
        self.assertEqual(r_txt.returncode, 0)
        self.assertIn("Exposé: closed", r_txt.stdout)
        self.assertIn("topLeft:", r_txt.stdout)

        r_set = self._run_cli("set", "defaultScope", "workspace")
        self.assertEqual(r_set.returncode, 0, r_set.stderr)
        r_set2 = self._run_cli("set", "hotCornerDelayMs", "180")
        self.assertEqual(r_set2.returncode, 0, r_set2.stderr)
        r_corner = self._run_cli("corner", "topRight", "lock")
        self.assertEqual(r_corner.returncode, 0, r_corner.stderr)

        r_check = self._run_cli("status", "--json")
        updated = json.loads(r_check.stdout)["config"]
        self.assertEqual(updated["defaultScope"], "workspace")
        self.assertEqual(updated["hotCornerDelayMs"], 180)
        self.assertEqual(updated["hotCorners"]["topRight"], "lock")

        # Invalid arguments exit 2
        self.assertEqual(self._run_cli("set", "hotCornerDelayMs", "9999").returncode, 2)
        self.assertEqual(self._run_cli("corner", "topLeft", "bogus").returncode, 2)
        self.assertEqual(self._run_cli("trigger-corner", "nope").returncode, 2)
        self.assertEqual(self._run_cli("unknown-cmd").returncode, 2)

        # Off corner and locked mode refuse cleanly (exit 0)
        self.assertEqual(self._run_cli("trigger-corner", "bottomRight").returncode, 0)
        self.assertEqual(self._run_cli("trigger-corner", "topLeft", locked=True).returncode, 0)
        self.assertEqual(self._run_cli("toggle", locked=True).returncode, 0)
        self.assertEqual(self._run_cli("all", locked=True).returncode, 0)
        self.assertEqual(self._run_cli("app", locked=True).returncode, 0)

    def test_hypr_bindings_and_gesture_wired(self):
        bindings = (HYPR / "bindings.conf").read_text(encoding="utf-8")
        self.assertIn("bind = $mod, E, exec, obuntu-expose toggle", bindings)
        self.assertIn("bind = $mod ALT, E, exec, obuntu-expose app", bindings)

        inp = (HYPR / "input.conf").read_text(encoding="utf-8")
        self.assertIn("gesture = 4, up, dispatcher, exec, obuntu-expose toggle", inp)


if __name__ == "__main__":
    unittest.main()
