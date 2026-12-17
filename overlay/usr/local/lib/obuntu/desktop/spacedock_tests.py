"""Unit tests for desktop/spacedock.py, obuntu-dock style switching, and the
scoped Omarchy-to-Obuntu helper bridge.

Run: cd overlay/usr/local/lib/obuntu && python3 -m unittest -q desktop.spacedock_tests
"""

from __future__ import annotations

import json
import os
import pathlib
import subprocess
import sys
import tempfile
import unittest

import obuntu_testenv  # noqa: F401
from desktop import spacedock as sd

OVERLAY = pathlib.Path(__file__).resolve().parents[5]
REPO = OVERLAY.parent
BRIDGE_BIN = OVERLAY / "usr/local/lib/obuntu/spacedock/bin"
OBUNTU_DOCK = OVERLAY / "usr/local/bin/obuntu-dock"
SPACEDOCK_HOST = OVERLAY / "usr/share/obuntu/quickshell/spacedock/shell.qml"


def make_fake_upstream(root: pathlib.Path, version: str = "0.13.1") -> pathlib.Path:
    up = root / "fake-upstream"
    up.mkdir(parents=True, exist_ok=True)
    (up / "manifest.json").write_text(json.dumps({
        "schemaVersion": 1,
        "id": "priard.spacedock",
        "name": "Spacedock",
        "version": version,
        "license": "MIT",
        "entryPoints": {"overlay": "Spacedock.qml"},
    }), encoding="utf-8")
    (up / "Spacedock.qml").write_text("import QtQuick\nItem {}\n", encoding="utf-8")
    (up / "DockWindow.qml").write_text("import QtQuick\nItem {}\n", encoding="utf-8")
    (up / "Model.js").write_text(".pragma library\n", encoding="utf-8")
    return up


class SpacedockManagerTests(unittest.TestCase):
    def setUp(self):
        self._td = tempfile.TemporaryDirectory(prefix="obuntu-spacedock-test-")
        self.td = pathlib.Path(self._td.name)
        self.env = {
            **os.environ,
            "HOME": str(self.td / "home"),
            "XDG_CONFIG_HOME": str(self.td / "cfg"),
            "XDG_DATA_HOME": str(self.td / "data"),
            "XDG_STATE_HOME": str(self.td / "state"),
            "XDG_RUNTIME_DIR": str(self.td / "run"),
            "WAYLAND_DISPLAY": "wayland-test-sd",
            "OBUNTU_SPACEDOCK_HOST": str(SPACEDOCK_HOST),
            "OBUNTU_SPACEDOCK_BRIDGE_BIN": str(BRIDGE_BIN),
            "OBUNTU_SPACEDOCK_OMARCHY": str(OVERLAY / "usr/share/obuntu/quickshell/spacedock/omarchy"),
            "OBUNTU_DOCK_NO_SPAWN": "1",
        }
        for sub in ("home", "cfg", "data", "state", "run"):
            (self.td / sub).mkdir(parents=True, exist_ok=True)

    def tearDown(self):
        self._td.cleanup()

    def test_install_from_local_source_validates_and_replaces_atomically(self):
        src = make_fake_upstream(self.td, "0.13.1")
        st0 = sd.status(self.env)
        self.assertFalse(st0["installed"])
        self.assertEqual(st0["style"], "obuntu")

        res = sd.install(source=str(src), env=self.env)
        self.assertTrue(res["ok"])
        self.assertEqual(res["version"], "0.13.1")
        self.assertFalse(res["already_installed"])

        res2 = sd.install(source=str(src), env=self.env)
        self.assertTrue(res2["ok"])
        self.assertTrue(res2["already_installed"])

        # Rejects incomplete tree without overwriting good install
        bad = self.td / "bad-upstream"
        bad.mkdir()
        (bad / "manifest.json").write_text('{"id":"other.plugin"}', encoding="utf-8")
        res_bad = sd.install(source=str(bad), force=True, env=self.env)
        self.assertFalse(res_bad["ok"])
        st1 = sd.status(self.env)
        self.assertTrue(st1["installed"])
        self.assertEqual(st1["version"], "0.13.1")

    def test_remove_restores_obuntu_dock_and_keeps_spacedock_config(self):
        src = make_fake_upstream(self.td)
        self.assertTrue(sd.install(source=str(src), env=self.env)["ok"])
        sd.write_dock_style("spacedock", self.env)
        user_cfg = self.td / "home/.config/omarchy/spacedock.json"
        user_cfg.parent.mkdir(parents=True, exist_ok=True)
        user_cfg.write_text('{"pins":{"shelf":["firefox"]}}\n', encoding="utf-8")

        res = sd.remove(self.env)
        self.assertTrue(res["ok"])
        self.assertTrue(res["removed"])
        self.assertEqual(sd.read_dock_settings(self.env)["style"], "obuntu")
        self.assertFalse(sd.status(self.env)["installed"])
        self.assertTrue(user_cfg.is_file())

    def test_sync_wallpaper_link(self):
        wp = self.td / "wall.png"
        wp.write_bytes(b"PNG")
        cur = self.td / "cfg/obuntu/current"
        cur.mkdir(parents=True)
        (cur / "wallpaper").symlink_to(wp)
        sd.sync_wallpaper_link(self.env)
        dst = self.td / "state/omarchy/current/background"
        self.assertTrue(dst.is_symlink())
        self.assertEqual(dst.resolve(), wp.resolve())

    def test_build_launch_env_prepends_bridge_bin_without_duplicating(self):
        le = sd.build_launch_env(self.env)
        parts = le["PATH"].split(":")
        self.assertEqual(parts[0], str(BRIDGE_BIN))
        self.assertEqual(parts.count(str(BRIDGE_BIN)), 1)
        self.assertEqual(le["OBUNTU_SPACEDOCK_HOST"], str(SPACEDOCK_HOST))

    def test_obuntu_dock_style_set_and_toggle(self):
        r = subprocess.run([sys.executable, str(OBUNTU_DOCK), "get"], env=self.env, capture_output=True, text=True, check=True)
        self.assertEqual(json.loads(r.stdout)["style"], "obuntu")

        subprocess.run([sys.executable, str(OBUNTU_DOCK), "set", "style", "spacedock"], env=self.env, check=True)
        r2 = subprocess.run([sys.executable, str(OBUNTU_DOCK), "get"], env=self.env, capture_output=True, text=True, check=True)
        self.assertEqual(json.loads(r2.stdout)["style"], "spacedock")

        subprocess.run([sys.executable, str(OBUNTU_DOCK), "set", "style", "toggle"], env=self.env, check=True)
        r3 = subprocess.run([sys.executable, str(OBUNTU_DOCK), "get"], env=self.env, capture_output=True, text=True, check=True)
        self.assertEqual(json.loads(r3.stdout)["style"], "obuntu")

        bad = subprocess.run([sys.executable, str(OBUNTU_DOCK), "set", "style", "bogus"], env=self.env, capture_output=True, text=True)
        self.assertEqual(bad.returncode, 2)

    def test_scoped_omarchy_bridge_scripts(self):
        # 1. omarchy dock visibility & pinned
        sd.write_dock_style("spacedock", self.env)
        r = subprocess.run([str(BRIDGE_BIN / "omarchy"), "dock", "visibility"], env=self.env, capture_output=True, text=True, check=True)
        self.assertEqual(r.stdout.strip(), "off")

        subprocess.run([str(BRIDGE_BIN / "omarchy"), "dock", "visibility", "smart"], env=self.env, check=True)
        cfg = sd.read_dock_settings(self.env)
        self.assertEqual(cfg["style"], "obuntu")
        self.assertEqual(cfg["autohide"], "smart")

        r2 = subprocess.run([str(BRIDGE_BIN / "omarchy"), "dock", "visibility"], env=self.env, capture_output=True, text=True, check=True)
        self.assertEqual(r2.stdout.strip(), "smart")

        pins_file = self.td / "cfg/obuntu/dock.json"
        pins_file.write_text(json.dumps([{"name": "Zen", "entryId": "zen"}, {"name": "Files", "entryId": "thunar"}]), encoding="utf-8")
        r3 = subprocess.run([str(BRIDGE_BIN / "omarchy"), "dock", "pinned"], env=self.env, capture_output=True, text=True, check=True)
        self.assertEqual(r3.stdout.strip().splitlines(), ["zen", "thunar"])

        # 2. omarchy-theme-color reads Obuntu shell.json
        cur = self.td / "cfg/obuntu/current"
        cur.mkdir(parents=True, exist_ok=True)
        (cur / "shell.json").write_text(json.dumps({"colors": {"bg": "#111111", "fg": "#eeeeee", "accent": "#c8f560"}}), encoding="utf-8")
        rc = subprocess.run([str(BRIDGE_BIN / "omarchy-theme-color"), "accent"], env=self.env, capture_output=True, text=True, check=True)
        self.assertEqual(rc.stdout.strip(), "#c8f560")

        # 3. omarchy-i18n
        ri = subprocess.run([str(BRIDGE_BIN / "omarchy-i18n"), "tailscale.sendToTitle", "my-laptop"], env=self.env, capture_output=True, text=True, check=True)
        self.assertEqual(ri.stdout.strip(), "Send to my-laptop")

    def test_host_qml_commons_and_window_preview_files_exist_and_packaged(self):
        for rel in (
            "usr/local/bin/obuntu-spacedock",
            "usr/share/obuntu/quickshell/spacedock/shell.qml",
            "usr/share/obuntu/quickshell/spacedock/AppWindowPreview.qml",
            "usr/share/obuntu/quickshell/spacedock/Commons/qmldir",
            "usr/share/obuntu/quickshell/spacedock/Commons/Color.qml",
            "usr/share/obuntu/quickshell/spacedock/Commons/Style.qml",
            "usr/share/obuntu/quickshell/spacedock/Commons/I18n.qml",
            "usr/share/obuntu/quickshell/spacedock/Commons/Util.qml",
            "usr/share/obuntu/quickshell/spacedock/omarchy/shell/services/AppLibrary.qml",
            "usr/share/obuntu/quickshell/spacedock/omarchy/shell/plugins/dock/AppGrid.qml",
        ):
            self.assertTrue((OVERLAY / rel).is_file(), f"missing {rel}")
        # Verify Dock.qml yields cleanly when style == spacedock
        dock_qml = (OVERLAY / "usr/share/obuntu/quickshell/panels/Dock.qml").read_text(encoding="utf-8")
        self.assertIn('dockStyle !== "spacedock"', dock_qml)
        # Verify AppWindowPreview keeps Spacedock revealed on hover
        pv_qml = (OVERLAY / "usr/share/obuntu/quickshell/spacedock/AppWindowPreview.qml").read_text(encoding="utf-8")
        self.assertIn("ScreencopyView", pv_qml)
        self.assertIn("dockWindow.revealed = true", pv_qml)
        # Verify build-obuntu-debs.sh packages obuntu-spacedock and spacedock/ bridge into obuntu-desktop
        build_sh = (REPO / "scripts/build-obuntu-debs.sh").read_text(encoding="utf-8")
        self.assertIn('"usr/local/bin/obuntu-spacedock"', build_sh)
        self.assertIn('"usr/local/lib/obuntu/spacedock/"', build_sh)


if __name__ == "__main__":
    unittest.main()
