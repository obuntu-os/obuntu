"""Unit tests for desktop/spacedock.py, obuntu-dock style switching, and the
scoped Omarchy-to-Obuntu helper bridge.

Run: cd overlay/usr/local/lib/obuntu && python3 -m unittest -q desktop.spacedock_tests
"""

from __future__ import annotations

import hashlib
import io
import json
import os
import pathlib
import re
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest import mock

import obuntu_testenv  # noqa: F401
from desktop import spacedock as sd

OVERLAY = pathlib.Path(__file__).resolve().parents[5]
REPO = OVERLAY.parent
BRIDGE_BIN = OVERLAY / "usr/local/lib/obuntu/spacedock/bin"
OBUNTU_DOCK = OVERLAY / "usr/local/bin/obuntu-dock"
SPACEDOCK_HOST = OVERLAY / "usr/share/obuntu/quickshell/spacedock/shell.qml"


def make_fake_upstream(root: pathlib.Path, version: str = "0.13.2") -> pathlib.Path:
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


def make_fake_tarball_bytes(version: str = "0.13.2") -> bytes:
    buf = io.BytesIO()
    prefix = f"spacedock-{version}"
    files = {
        f"{prefix}/manifest.json": json.dumps({
            "schemaVersion": 1,
            "id": "priard.spacedock",
            "name": "Spacedock",
            "version": version,
            "license": "MIT",
            "entryPoints": {"overlay": "Spacedock.qml"},
        }).encode("utf-8"),
        f"{prefix}/Spacedock.qml": b"import QtQuick\nItem {}\n",
        f"{prefix}/DockWindow.qml": b"import QtQuick\nItem {}\n",
        f"{prefix}/Model.js": b".pragma library\n",
    }
    with tarfile.open(fileobj=buf, mode="w:gz") as tf:
        for name, data in files.items():
            info = tarfile.TarInfo(name=name)
            info.size = len(data)
            tf.addfile(info, io.BytesIO(data))
    return buf.getvalue()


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
            "OBUNTU_SPACEDOCK_DIR": str(self.td / "data/obuntu/spacedock/upstream"),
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
        # Verify AppWindowPreview keeps Spacedock revealed on hover and raises floating z-order
        pv_qml = (OVERLAY / "usr/share/obuntu/quickshell/spacedock/AppWindowPreview.qml").read_text(encoding="utf-8")
        self.assertIn("ScreencopyView", pv_qml)
        self.assertIn("dockWindow.revealed = true", pv_qml)
        self.assertIn("alterzorder top,address:", pv_qml)
        # Verify build-obuntu-debs.sh packages obuntu-spacedock and spacedock/ bridge into obuntu-desktop
        build_sh = (REPO / "scripts/build-obuntu-debs.sh").read_text(encoding="utf-8")
        self.assertIn('"usr/local/bin/obuntu-spacedock"', build_sh)
        self.assertIn('"usr/local/lib/obuntu/spacedock/"', build_sh)

    def test_pinned_ref_and_sha256_are_valid(self):
        m = re.fullmatch(r"v(\d+)\.(\d+)\.(\d+)", sd.PINNED_REF)
        self.assertIsNotNone(m, f"unexpected PINNED_REF: {sd.PINNED_REF!r}")
        semver = tuple(int(x) for x in m.groups())
        self.assertGreaterEqual(semver, (0, 13, 2))
        self.assertRegex(sd.PINNED_SHA256, r"^[0-9a-f]{64}$")
        st = sd.status(self.env)
        self.assertEqual(st["pinned_ref"], sd.PINNED_REF)
        self.assertEqual(st["pinned_sha256"], sd.PINNED_SHA256)

    def test_pinned_tarball_sha256_verification_pass_and_mismatch_fail_closed(self):
        pinned_ver = sd.PINNED_REF.lstrip("v")
        tgz_bytes = make_fake_tarball_bytes(pinned_ver)
        good_sha = hashlib.sha256(tgz_bytes).hexdigest().lower()

        def fake_urlopen(req, timeout=30):
            return io.BytesIO(tgz_bytes)

        with mock.patch("urllib.request.urlopen", side_effect=fake_urlopen), \
             mock.patch.object(sd, "PINNED_SHA256", good_sha):
            res = sd.install(ref=sd.PINNED_REF, env=self.env)
        self.assertTrue(res["ok"], res)
        self.assertEqual(res["version"], pinned_ver)
        self.assertEqual(res["sha256"], good_sha)
        self.assertTrue(sd.status(self.env)["installed"])

        # Mismatched SHA-256 must fail closed BEFORE opening/extracting the tarball
        # and must not overwrite the previously installed valid tree.
        with mock.patch("urllib.request.urlopen", side_effect=fake_urlopen), \
             mock.patch.object(sd, "PINNED_SHA256", "0" * 64), \
             mock.patch("tarfile.open") as tar_open_spy:
            bad_res = sd.install(ref=sd.PINNED_REF, force=True, env=self.env)
        self.assertFalse(bad_res["ok"])
        self.assertIn("SHA-256 mismatch", bad_res["error"])
        tar_open_spy.assert_not_called()
        st_after = sd.status(self.env)
        self.assertTrue(st_after["installed"])
        self.assertEqual(st_after["version"], pinned_ver)

    def test_update_advances_version_and_restarts_if_running(self):
        pinned_ver = sd.PINNED_REF.lstrip("v")
        old_src = make_fake_upstream(self.td / "old", "0.13.1")
        new_src = make_fake_upstream(self.td / "new", pinned_ver)

        res0 = sd.install(source=str(old_src), env=self.env)
        self.assertTrue(res0["ok"])
        self.assertEqual(res0["version"], "0.13.1")
        self.assertTrue(sd.status(self.env)["update_available"])

        # Update while stopped -> updates tree, does not start Spacedock
        with mock.patch.object(sd, "is_running", return_value=False), \
             mock.patch.object(sd, "start") as start_spy:
            res_upd = sd.update(ref=sd.PINNED_REF, source=str(new_src), env=self.env)
        self.assertTrue(res_upd["ok"], res_upd)
        self.assertTrue(res_upd["updated"])
        self.assertEqual(res_upd["previous_version"], "0.13.1")
        self.assertEqual(res_upd["version"], pinned_ver)
        self.assertFalse(res_upd["restarted"])
        start_spy.assert_not_called()
        self.assertFalse(sd.status(self.env)["update_available"])

        # Calling update again at pinned version without --force is a clean no-op
        with mock.patch.object(sd, "is_running", return_value=True), \
             mock.patch.object(sd, "start") as start_spy:
            res_noop = sd.update(ref=sd.PINNED_REF, env=self.env)
        self.assertTrue(res_noop["ok"])
        self.assertFalse(res_noop["updated"])
        self.assertTrue(res_noop["already_up_to_date"])
        self.assertFalse(res_noop["restarted"])
        start_spy.assert_not_called()

        # Re-install old version, then update while running -> restarts Spacedock
        self.assertTrue(sd.install(source=str(old_src), force=True, env=self.env)["ok"])
        with mock.patch.object(sd, "is_running", return_value=True), \
             mock.patch.object(sd, "start", return_value={"ok": True, "pid": 12345}) as start_spy:
            res_run = sd.update(ref=sd.PINNED_REF, source=str(new_src), env=self.env)
        self.assertTrue(res_run["ok"], res_run)
        self.assertTrue(res_run["updated"])
        self.assertEqual(res_run["previous_version"], "0.13.1")
        self.assertEqual(res_run["version"], pinned_ver)
        self.assertTrue(res_run["restarted"])
        start_spy.assert_called_once()

        # CLI `upgrade` alias works and restarts when running
        self.assertTrue(sd.install(source=str(old_src), force=True, env=self.env)["ok"])
        buf = io.StringIO()
        with mock.patch.dict(os.environ, self.env, clear=True), \
             mock.patch.object(sd, "is_running", return_value=True), \
             mock.patch.object(sd, "start", return_value={"ok": True, "pid": 54321}) as start_spy, \
             mock.patch("sys.stdout", buf):
            rc = sd.main(["upgrade", "--json", "--source", str(new_src)])
        self.assertEqual(rc, 0)
        cli_out = json.loads(buf.getvalue())
        self.assertTrue(cli_out["ok"])
        self.assertTrue(cli_out["updated"])
        self.assertTrue(cli_out["restarted"])
        start_spy.assert_called_once()

    def test_workspace_layout_bridge_handles_floating_and_all_layouts(self):
        bridge = BRIDGE_BIN / "omarchy-hyprland-workspace-layout-current"
        fdir = self.td / "run/obuntu-floating-ws"
        fdir.mkdir(parents=True, exist_ok=True)
        (fdir / "floating-ws-3").write_text("0x1234\n", encoding="utf-8")

        r_float = subprocess.run([str(bridge), "3"], env=self.env, capture_output=True, text=True, check=True)
        self.assertEqual(r_float.stdout.strip(), "floating")

        # Fake hyprctl on PATH to verify mapping for freedom/scrolling/master/dwindle
        fake_bin = self.td / "fake-bin"
        fake_bin.mkdir()
        fake_hyprctl = fake_bin / "hyprctl"
        fake_hyprctl.write_text(
            "#!/usr/bin/env bash\nprintf '{\"str\":\"%s\"}\\n' \"${FAKE_LAYOUT:-dwindle}\"\n",
            encoding="utf-8",
        )
        fake_hyprctl.chmod(0o755)
        for layout_in, expected in (
            ("freedom", "floating"),
            ("floating", "floating"),
            ("scrolling", "scrolling"),
            ("master", "dwindle"),
            ("dwindle", "dwindle"),
        ):
            env_l = {**self.env, "PATH": f"{fake_bin}:{self.env['PATH']}", "FAKE_LAYOUT": layout_in}
            res = subprocess.run([str(bridge), "1"], env=env_l, capture_output=True, text=True, check=True)
            self.assertEqual(res.stdout.strip(), expected, f"layout={layout_in}")

    def test_seed_readable_defaults_and_preserve_user_overrides(self):
        cfg_path = sd.spacedock_config_path(self.env)
        self.assertFalse(cfg_path.exists())

        # Fresh install seeds high-contrast opaque defaults (>=94% opacity, bar bg, border on)
        src = make_fake_upstream(self.td)
        res = sd.install(source=str(src), env=self.env)
        self.assertTrue(res["ok"])
        self.assertTrue(cfg_path.is_file())
        seeded = json.loads(cfg_path.read_text(encoding="utf-8"))
        self.assertGreaterEqual(seeded["opacity"], 94)
        self.assertEqual(seeded["background"], "bar")
        self.assertTrue(seeded["border"])
        self.assertEqual(cfg_path.stat().st_mode & 0o077, 0)
        self.assertEqual(cfg_path.parent.stat().st_mode & 0o022, 0)

        # Existing config with only pins gets missing contrast keys without losing pins
        cfg_path.write_text(json.dumps({"pins": {"shelf": ["zen"]}}) + "\n", encoding="utf-8")
        out2 = sd.seed_readable_defaults(self.env)
        self.assertTrue(out2["ok"])
        self.assertTrue(out2["changed"])
        merged = json.loads(cfg_path.read_text(encoding="utf-8"))
        self.assertEqual(merged["pins"], {"shelf": ["zen"]})
        self.assertEqual(merged["opacity"], 94)
        self.assertTrue(merged["border"])

        # Explicit user opacity/background/border overrides are never clobbered
        cfg_path.write_text(json.dumps({"opacity": 72, "background": "black", "border": False}) + "\n", encoding="utf-8")
        out3 = sd.seed_readable_defaults(self.env)
        self.assertTrue(out3["ok"])
        self.assertFalse(out3["changed"])
        kept = json.loads(cfg_path.read_text(encoding="utf-8"))
        self.assertEqual(kept, {"opacity": 72, "background": "black", "border": False})

    def test_commons_color_enforces_wcag_contrast_and_obuntu_dock_remains_default(self):
        color_qml = (OVERLAY / "usr/share/obuntu/quickshell/spacedock/Commons/Color.qml").read_text(encoding="utf-8")
        self.assertIn("_luminance", color_qml)
        self.assertIn("_contrast", color_qml)
        self.assertIn("_readableTone", color_qml)
        self.assertIn("5.5", color_qml)
        host_qml = SPACEDOCK_HOST.read_text(encoding="utf-8")
        self.assertIn("Commons.Color", host_qml)

        # Obuntu dock stays visible by default (style=obuntu, autohide=off, apps_button=on)
        dcfg = sd.read_dock_settings(self.env)
        self.assertEqual(dcfg["style"], "obuntu")
        self.assertEqual(dcfg["autohide"], "off")
        self.assertEqual(dcfg["apps_button"], "on")


if __name__ == "__main__":
    unittest.main()
