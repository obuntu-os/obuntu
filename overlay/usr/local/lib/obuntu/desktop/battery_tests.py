"""Unit tests for Obuntu's TopBar dynamic battery icon and low-battery warnings.

Verifies:
- Pure-JS BatteryHelper.js (tests/test-battery-helper.mjs via node)
- BatteryHelper.js structure (.pragma library, fillRatio, levelState, nextWarning)
- TopBar.qml no longer hardcodes the static full battery glyph and wires
  BatteryHelper, sysfs battery status capture, hidden-bar polling, vector fill
  icon, theme tokens, and obuntu-battery-low desktop notifications.

Run: cd overlay/usr/local/lib/obuntu && python3 -m unittest -v desktop.battery_tests
"""
from __future__ import annotations

import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import pathlib
import re
import shutil
import subprocess
import unittest

LIB = pathlib.Path(__file__).resolve().parents[1]  # .../overlay/usr/local/lib/obuntu
ROOT = LIB.parents[4]
PANELS = ROOT / "overlay/usr/share/obuntu/quickshell/panels"
TOPBAR_QML = PANELS / "TopBar.qml"
BATTERY_JS = PANELS / "BatteryHelper.js"
JS_TEST = ROOT / "tests/test-battery-helper.mjs"


class BatteryTests(unittest.TestCase):
    def test_js_battery_helper_suite(self):
        node = shutil.which("node")
        if not node:
            self.skipTest("node not installed")
        res = subprocess.run([node, str(JS_TEST)], capture_output=True, text=True, check=False)
        self.assertEqual(res.returncode, 0, res.stdout + "\n" + res.stderr)
        self.assertIn("battery helper tests ok", res.stdout)

    def test_battery_helper_js_structure(self):
        self.assertTrue(BATTERY_JS.is_file(), "BatteryHelper.js missing")
        src = BATTERY_JS.read_text(encoding="utf-8")
        self.assertTrue(src.startswith(".pragma library"))
        for fn in ("function fillRatio(", "function levelState(", "function nextWarning("):
            self.assertIn(fn, src)

    def test_topbar_dynamic_battery_and_warnings(self):
        qml = TOPBAR_QML.read_text(encoding="utf-8")
        # Must no longer hardcode the static full battery Nerd Font glyph (U+F0079)
        self.assertNotIn("\U000f0079", qml, "TopBar.qml still hardcodes static full battery glyph")

        # Imports and uses BatteryHelper
        self.assertIn('import "BatteryHelper.js" as BatteryHelper', qml)
        self.assertIn("BatteryHelper.fillRatio(", qml)
        self.assertIn("BatteryHelper.levelState(", qml)
        self.assertIn("BatteryHelper.nextWarning(", qml)

        # Captures battery status in statusProc alongside capacity (zero extra processes)
        self.assertIn("bat_st=$(cat /sys/class/power_supply/BAT*/status 2>/dev/null | head -n1)", qml)
        self.assertIn("property int batPct: -1", qml)
        self.assertIn('property string batStatus: ""', qml)
        self.assertIn("property int batWarnTier: 100", qml)

        # Keeps low-battery monitoring alive when the top bar is hidden
        self.assertIn("id: batHiddenTimer", qml)
        self.assertIn("running: !bar.visible", qml)
        self.assertIn("id: batMonitorProc", qml)

        # Low-battery synchronous desktop notification
        self.assertIn('"notify-send"', qml)
        self.assertIn("string:x-canonical-private-synchronous:obuntu-battery-low", qml)
        self.assertIn('"battery-caution"', qml)

        # Vector battery shell + dynamic fill + right nub + theme tokens (no hardcoded hex)
        bat_block = qml.split("id: batChip", 1)[1].split("// Power glyph", 1)[0]
        self.assertIn("id: batShell", bat_block)
        self.assertIn("id: batFill", bat_block)
        self.assertIn("id: batNub", bat_block)
        self.assertIn("bar.theme.red", bat_block)
        self.assertIn("Theme.redText", bat_block)
        self.assertIn("bar.theme.yellow", bat_block)
        self.assertIn("bar.theme.green", bat_block)
        self.assertIn("bar.theme.fg", bat_block)
        self.assertIn("activeFocusOnTab:", bat_block)
        self.assertIn("FocusRing {}", bat_block)
        self.assertIn('bar.openPanel("power"', bat_block)
        self.assertIsNone(
            re.search(r'"#[0-9a-fA-F]{3,8}"', bat_block),
            "Battery widget must not hardcode hex colours",
        )


if __name__ == "__main__":
    unittest.main()
