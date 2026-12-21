"""Unit tests for Obuntu's Unified Spotlight + Grouped Command Palette launcher.

Verifies:
- Pure-JS offline Spotlight helpers (tests/test-spotlight-helpers.mjs via node)
- obuntu-menu style status|full|compact|toggle CLI and launcher.json persistence
- obuntu-menu.json Launcher style inline choice-pill entry under look.bars
- MenuOverlay.qml Spotlight integration (auto file search, open window jump,
  unit/time/URL instant answers, optional compact Spotlight bar mode)

Run: cd overlay/usr/local/lib/obuntu && python3 -m unittest -v desktop.spotlight_tests
"""
from __future__ import annotations

import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import os
import pathlib
import shutil
import subprocess
import tempfile
import unittest

LIB = pathlib.Path(__file__).resolve().parents[1]  # .../overlay/usr/local/lib/obuntu
ROOT = LIB.parents[4]
SHARE = ROOT / "overlay/usr/share/obuntu"
BIN = ROOT / "overlay/usr/local/bin"
MENU_BIN = BIN / "obuntu-menu"
MENU_JSON = SHARE / "menu/obuntu-menu.json"
MENU_QML = SHARE / "quickshell/overlays/MenuOverlay.qml"
SPOT_JS = SHARE / "quickshell/overlays/SpotlightHelpers.js"
JS_TEST = ROOT / "tests/test-spotlight-helpers.mjs"


class SpotlightTests(unittest.TestCase):
    def test_js_spotlight_helpers_suite(self):
        node = shutil.which("node")
        if not node:
            self.skipTest("node not installed")
        res = subprocess.run([node, str(JS_TEST)], capture_output=True, text=True, check=False)
        self.assertEqual(res.returncode, 0, res.stdout + "\n" + res.stderr)
        self.assertIn("spotlight helper tests ok", res.stdout)

    def test_obuntu_menu_style_cli(self):
        with tempfile.TemporaryDirectory() as tmp:
            env = dict(os.environ)
            env["HOME"] = tmp
            env["XDG_CONFIG_HOME"] = str(pathlib.Path(tmp) / "cfg")
            env.pop("WAYLAND_DISPLAY", None)

            def run_style(*args):
                return subprocess.run(
                    [_sys.executable, str(MENU_BIN), "style", *args],
                    env=env,
                    capture_output=True,
                    text=True,
                    check=False,
                )

            # Default without launcher.json is full
            r = run_style("status")
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertEqual(r.stdout.strip(), "full")

            # Switch to compact and verify launcher.json written cleanly
            r = run_style("compact")
            self.assertEqual(r.returncode, 0, r.stderr)
            cfg_path = pathlib.Path(env["XDG_CONFIG_HOME"]) / "obuntu/launcher.json"
            self.assertTrue(cfg_path.is_file())
            self.assertEqual(json.loads(cfg_path.read_text()), {"compact": True})
            self.assertEqual(run_style("status").stdout.strip(), "compact")

            # Preserve unrelated keys in launcher.json when toggling back to full
            cfg_path.write_text(json.dumps({"compact": True, "custom_key": 42}) + "\n")
            r = run_style("full")
            self.assertEqual(r.returncode, 0, r.stderr)
            saved = json.loads(cfg_path.read_text())
            self.assertEqual(saved, {"compact": False, "custom_key": 42})
            self.assertEqual(run_style().stdout.strip(), "full")

            # Toggle flips full -> compact -> full
            self.assertEqual(run_style("toggle").returncode, 0)
            self.assertEqual(run_style("status").stdout.strip(), "compact")
            self.assertEqual(run_style("toggle").returncode, 0)
            self.assertEqual(run_style("status").stdout.strip(), "full")

            # Invalid value exits 2
            bad = run_style("bogus")
            self.assertEqual(bad.returncode, 2)
            self.assertIn("status|full|compact", bad.stderr)

    def test_launcher_style_menu_entry(self):
        data = json.loads(MENU_JSON.read_text())
        look_bars = data["menus"]["look.bars"]["items"]
        item = next((i for i in look_bars if i.get("id") == "launcher_style"), None)
        self.assertIsNotNone(item, "launcher_style item missing from look.bars")
        self.assertEqual(item["label"], "Launcher style")
        self.assertEqual(item["state"], "obuntu-menu style status")
        self.assertEqual(
            [(c["value"], c["label"], c["cmd"]) for c in item["choices"]],
            [
                ("full", "Full menu", "obuntu-menu style full"),
                ("compact", "Spotlight bar", "obuntu-menu style compact"),
            ],
        )

    def test_menu_overlay_spotlight_integration(self):
        self.assertTrue(SPOT_JS.is_file())
        js_src = SPOT_JS.read_text()
        self.assertTrue(js_src.startswith(".pragma library"))
        for fn in ("function convertUnit(", "function worldTime(", "function detectUrl("):
            self.assertIn(fn, js_src)

        qml = MENU_QML.read_text()
        self.assertIn('import "SpotlightHelpers.js" as Spot', qml)
        self.assertIn(".convertUnit(", qml)
        self.assertIn(".worldTime(", qml)
        self.assertIn(".detectUrl(", qml)
        self.assertIn("autoFileSearchDebounce", qml)
        self.assertIn("hyprctl -j clients", qml)
        self.assertIn('header("Open windows")', qml)
        self.assertIn('header("Files")', qml)
        self.assertIn("movetoworkspace", qml)
        self.assertIn("alterzorder", qml)
        self.assertIn("launcher.json", qml)
        self.assertIn("compactCollapsed", qml)
        self.assertIn("browseExpanded", qml)
        # launcher.json FileView must suppress missing-file log spam
        cfg_block = qml.split("id: launcherConfigFile", 1)[1].split("}", 1)[0]
        self.assertIn("printErrors: false", cfg_block)


if __name__ == "__main__":
    unittest.main()
