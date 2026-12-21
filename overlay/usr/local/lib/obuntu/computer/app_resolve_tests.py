"""Offline tests: open_app understands settings, generic names and missing targets (computer.app_resolve)."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import atexit
import os
import pathlib
import shutil
import sys
import tempfile
import unittest

_TMP = tempfile.mkdtemp(prefix="obuntu-app-resolve-tests-")
atexit.register(shutil.rmtree, _TMP, True)
os.environ.update(HOME=_TMP, XDG_CONFIG_HOME=f"{_TMP}/config", XDG_DATA_HOME=f"{_TMP}/data", XDG_DATA_DIRS=f"{_TMP}/sys")
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

from computer import app_resolve as R  # noqa: E402

CAPS = [
    {"id": "appearance.mode", "description": "Light or dark mode for the desktop.", "settable": True},
    {"id": "audio.volume", "description": "Output volume in percent.", "settable": True},
    {"id": "display.night_light", "description": "Warm the screen colours at night.", "settable": True},
    {"id": "notifications.dnd", "description": "Do not disturb: hold notification pop-ups.", "settable": True},
    {"id": "network.wifi", "description": "Wi-Fi radio on or off.", "settable": True},
    {"id": "apps.running", "description": "Apps that are running.", "settable": False},
    {"id": "apps.default_browser", "description": "Default web browser, e.g. firefox.", "settable": True},
]


class InferTargetTests(unittest.TestCase):
    def test_recovers_target_from_say(self) -> None:
        self.assertEqual(R.infer_app_target("Opening the browser"), "browser")
        self.assertEqual(R.infer_app_target("Opening settings"), "settings")
        self.assertEqual(R.infer_app_target("Launching Firefox."), "Firefox")
        self.assertEqual(R.infer_app_target("Opening the Files app"), "Files")

    def test_generic_say_gives_nothing(self) -> None:
        for say in ("Opening the app", "Opening it", "", "Clicking the button"):
            self.assertEqual(R.infer_app_target(say), "", say)


class SettingTests(unittest.TestCase):
    def test_settings_named_as_apps_are_recognised(self) -> None:
        self.assertEqual(R.setting_matches("dark mode", CAPS)[0], "appearance.mode")
        self.assertEqual(R.setting_matches("volume", CAPS)[0], "audio.volume")
        self.assertEqual(R.setting_matches("night light settings", CAPS)[0], "display.night_light")
        self.assertEqual(R.setting_matches("do not disturb", CAPS)[0], "notifications.dnd")
        self.assertEqual(R.setting_matches("wifi", CAPS)[0], "network.wifi")

    def test_real_apps_and_read_only_caps_are_not_settings(self) -> None:
        self.assertEqual(R.setting_matches("firefox", CAPS), [])
        self.assertEqual(R.setting_matches("running", CAPS), [])  # apps.running is not settable
        self.assertEqual(R.setting_matches("default browser", CAPS), ["apps.default_browser"])

    def test_messages_steer_the_model(self) -> None:
        self.assertIn('"set"', R.setting_hint("dark mode", CAPS))
        self.assertIn("appearance.mode", R.not_an_app_message("dark mode", [], CAPS))
        self.assertIn('needs "target"', R.not_an_app_message("", [], CAPS))
        msg = R.not_an_app_message("new tab", [{"class": "firefox"}], CAPS)
        self.assertIn("focus_window", msg)
        self.assertIn("firefox", msg)


class ToActionTests(unittest.TestCase):
    def test_open_app_without_target_uses_say_or_errors(self) -> None:
        from computer.providers import jsonplan
        from computer.providers.base import ProviderError

        class _Obs:
            geometry = None

        act = jsonplan.to_action({"action": "open_app", "say": "Opening the browser"}, _Obs(), mode="pixels")
        self.assertEqual((act.kind, act.target), ("open_app", "browser"))
        with self.assertRaises(ProviderError):
            jsonplan.to_action({"action": "open_app", "say": "Opening the app"}, _Obs(), mode="pixels")
        act = jsonplan.to_action({"action": "open_app", "target": "thunar", "say": "Opening the app"}, _Obs(),
                                 mode="pixels")
        self.assertEqual(act.target, "thunar")


class ResolveCommandTests(unittest.TestCase):
    def test_generic_names_resolve_and_empty_does_not(self) -> None:
        from computer import actuator
        self.assertIsNone(actuator.resolve_app_command(""))
        self.assertIsNotNone(actuator.resolve_app_command("settings"))
        self.assertIsNotNone(actuator.resolve_app_command("browser"))
        self.assertIsNone(actuator.resolve_app_command("definitely-not-an-installed-app-xyz"))


if __name__ == "__main__":
    unittest.main()
