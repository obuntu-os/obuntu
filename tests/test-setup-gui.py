#!/usr/bin/env python3
"""Unit tests for Obuntu's graphical installer/customizer GUI and optional obuntu-phone package split.

Verifies:
  1. `obuntu-phone` is built as its own standalone optional .deb (NOT in `obuntu-workstation` Depends,
     only in `Suggests`; phone files removed from `obuntu-ai`).
  2. Declarative choices JSON schema (`--apply-json` / `--dry-run`) maps cleanly to `obuntu-installer`
     autoinstall & post-install choices for Bare (all optional modules off), Standard, and Custom
     profiles (including `phone_companion`, `android_apps`, `windows_apps`, `window_layout`,
     `file_manager`, `browser`, `theme`).
  3. Secrets (passwords) are never written to `/target/etc/obuntu/setup-choices.json`.
  4. `obuntu-setup-gui` CLI (`--state`, `--emit-json`, `--apply --dry-run`, `--output`) works
     deterministically without a display.
  5. `iso/installer/obuntu-installer-gui` uses `obuntu-setup-gui --install` when `$WAYLAND_DISPLAY`
     is active and falls back transparently to TUI `obuntu-installer` on TTY/headless.
"""
from __future__ import annotations

import base64
import json
import os
import pathlib
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
import yaml

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "overlay/usr/local/lib/obuntu"))

from installer import setup_backend as sb  # noqa: E402

INSTALLER = ROOT / "iso/installer/obuntu-installer"
INSTALLER_GUI_HOOK = ROOT / "iso/installer/obuntu-installer-gui"
SETUP_GUI_BIN = ROOT / "overlay/usr/local/bin/obuntu-setup-gui"
AUTOINSTALL_SRC = ROOT / "iso/autoinstall/user-data"
BUILD_DEBS = ROOT / "scripts/build-obuntu-debs.sh"


def _extract_setup_choices_json(late_cmd: str) -> dict:
    m = re.search(r"printf '%s' '([A-Za-z0-9+/=]+)' \| base64 -d > /target/etc/obuntu/setup-choices\.json", late_cmd)
    assert m is not None, f"setup-choices.json command missing from: {late_cmd}"
    return json.loads(base64.b64decode(m.group(1)).decode("utf-8"))


class ObuntuPhonePackageSplitTests(unittest.TestCase):
    def test_build_debs_splits_obuntu_phone_as_optional_only(self):
        if not shutil.which("dpkg-deb"):
            self.skipTest("dpkg-deb not installed")
        with tempfile.TemporaryDirectory(prefix="obuntu-phone-deb-test-") as td:
            res = subprocess.run(
                ["bash", str(BUILD_DEBS), td],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res.returncode, 0, f"build-obuntu-debs.sh failed:\n{res.stdout}\n{res.stderr}")
            out_dir = pathlib.Path(td)
            debs = {p.name.split("_")[0]: p for p in out_dir.glob("obuntu-*.deb")}
            for expected in ("obuntu-core", "obuntu-desktop", "obuntu-security", "obuntu-ai", "obuntu-phone", "obuntu-workstation"):
                self.assertIn(expected, debs, f"Missing {expected} in {sorted(debs)}")

            # obuntu-workstation MUST NOT depend on obuntu-phone (Suggests only!)
            ws_depends = subprocess.check_output(["dpkg-deb", "-f", str(debs["obuntu-workstation"]), "Depends"], text=True)
            ws_suggests = subprocess.check_output(["dpkg-deb", "-f", str(debs["obuntu-workstation"]), "Suggests"], text=True)
            self.assertNotIn("obuntu-phone", ws_depends, f"obuntu-phone leaked into obuntu-workstation Depends: {ws_depends}")
            self.assertIn("obuntu-phone", ws_suggests, f"obuntu-phone missing from obuntu-workstation Suggests: {ws_suggests}")

            # obuntu-phone must cleanly replace pre-split obuntu-ai packages on upgrade
            phone_breaks = subprocess.check_output(["dpkg-deb", "-f", str(debs["obuntu-phone"]), "Breaks"], text=True)
            phone_replaces = subprocess.check_output(["dpkg-deb", "-f", str(debs["obuntu-phone"]), "Replaces"], text=True)
            self.assertIn("obuntu-ai (<<", phone_breaks)
            self.assertIn("obuntu-ai (<<", phone_replaces)

            # Phone companion files live in obuntu-phone, NOT in obuntu-ai
            phone_contents = subprocess.check_output(["dpkg-deb", "-c", str(debs["obuntu-phone"])], text=True)
            ai_contents = subprocess.check_output(["dpkg-deb", "-c", str(debs["obuntu-ai"])], text=True)
            desk_contents = subprocess.check_output(["dpkg-deb", "-c", str(debs["obuntu-desktop"])], text=True)
            for rel in (
                "./usr/local/bin/obuntu-phone",
                "./usr/local/bin/obuntu-polkit-agent",
                "./etc/systemd/user/obuntu-phone.service",
                "./etc/systemd/user/obuntu-polkit-agent.service",
                "./usr/local/lib/obuntu/companion/core.py",
                "./usr/share/obuntu/phone/index.html",
            ):
                self.assertIn(rel, phone_contents, f"{rel} missing from obuntu-phone .deb")
                self.assertNotIn(rel, ai_contents, f"{rel} still present in obuntu-ai .deb")

            # Both original Obuntu SpaceDock themes are packaged in obuntu-desktop
            for theme_id in ("obuntu-spacedock-light", "obuntu-spacedock-dark"):
                for fname in ("theme.toml", "colors.toml", "wallpaper.jpg"):
                    rel = f"./usr/share/obuntu/themes/{theme_id}/{fname}"
                    self.assertIn(rel, desk_contents, f"{rel} missing from obuntu-desktop .deb")

    def test_build_debs_classifies_setup_gui_into_desktop(self):
        script = BUILD_DEBS.read_text(encoding="utf-8")
        self.assertIn('"usr/local/bin/obuntu-setup-gui"', script)
        self.assertIn('"usr/share/applications/obuntu-setup-gui.desktop"', script)
        self.assertIn('"usr/local/lib/obuntu/installer/"', script)

    def test_desktop_file_has_required_keys(self):
        desktop = (ROOT / "overlay/usr/share/applications/obuntu-setup-gui.desktop").read_text(encoding="utf-8")
        for key in ("Type=Application", "Name=Obuntu Setup Customizer", "Exec=obuntu-setup-gui", "StartupWMClass=dev.obuntu.setup"):
            self.assertIn(key, desktop)


class InstallerApplyJsonTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="obuntu-apply-json-")
        self.work = pathlib.Path(self.tmp.name)
        self.autoinstall = self.work / "autoinstall.yaml"
        shutil.copy2(AUTOINSTALL_SRC, self.autoinstall)

    def tearDown(self):
        self.tmp.cleanup()

    def _run_apply(self, payload: dict) -> tuple[subprocess.CompletedProcess, dict]:
        choices_file = self.work / "choices.json"
        choices_file.write_text(json.dumps(payload, indent=2), encoding="utf-8")
        env = dict(os.environ)
        env["OBUNTU_AUTOINSTALL"] = str(self.autoinstall)
        env["OBUNTU_INSTALLER_DRY_RUN"] = "1"
        env["OBUNTU_INSTALLER_LOG"] = str(self.work / "installer.log")
        res = subprocess.run(
            ["bash", str(INSTALLER), "--apply-json", str(choices_file), "--dry-run"],
            env=env,
            capture_output=True,
            text=True,
        )
        cfg = yaml.safe_load(self.autoinstall.read_text(encoding="utf-8"))["autoinstall"]
        return res, cfg

    def test_bare_profile_keeps_all_optional_modules_off(self):
        payload = sb.profile_defaults("bare")
        payload["mode"] = "install"
        payload["install"].update({
            "disk": "/dev/fakedisk0",
            "encrypt": True,
            "filesystem": "ext4",
            "realname": "Bare User",
            "username": "bareuser",
            "hostname": "bare-box",
            "password": "secret-password-1",
            "keyboard": "gb",
            "timezone": "Europe/London",
        })
        res, cfg = self._run_apply(payload)
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertIn("[dry-run] wipefs -af /dev/fakedisk0", res.stdout)
        self.assertNotIn("interactive-sections", cfg)
        self.assertEqual(cfg["identity"]["username"], "bareuser")
        self.assertTrue(cfg["identity"]["password"].startswith("$6$"))

        first = cfg["late-commands"][0]
        self.assertIn("SET=bare\\n", first)
        self.assertIn("FILES=flea\\n", first)
        self.assertIn("BROWSER=zen\\n", first)
        self.assertIn("ADDONS=\\n", first)
        self.assertEqual(sum("setup-choices" in c for c in cfg["late-commands"]), 1)

        decl = _extract_setup_choices_json(first)
        self.assertEqual(decl["profile"], "bare")
        self.assertEqual(decl["file_manager"], "flea")
        self.assertEqual(decl["browser"], "zen")
        self.assertEqual(decl["window_layout"], "freedom")
        for mod_key in ("phone_companion", "android_apps", "windows_apps", "local_ai", "developer", "office", "media", "enterprise"):
            self.assertFalse(decl["modules"][mod_key], f"Bare profile enabled optional module {mod_key}")
        self.assertEqual(decl["modules"]["antivirus"], "off")
        self.assertNotIn("secret-password-1", json.dumps(decl))

    def test_standard_profile_leaves_phone_companion_off_by_default(self):
        payload = sb.profile_defaults("standard")
        payload["mode"] = "install"
        payload["install"].update({
            "disk": "/dev/fakedisk0",
            "encrypt": False,
            "filesystem": "ext4",
            "username": "stduser",
            "hostname": "std-box",
            "password": "secret-password-2",
        })
        res, cfg = self._run_apply(payload)
        self.assertEqual(res.returncode, 0, res.stderr)
        first = cfg["late-commands"][0]
        self.assertIn("SET=standard\\n", first)
        self.assertIn("ADDONS=\\n", first)
        decl = _extract_setup_choices_json(first)
        self.assertFalse(decl["modules"]["phone_companion"])
        self.assertFalse(decl["modules"]["android_apps"])
        self.assertFalse(decl["modules"]["windows_apps"])

    def test_custom_profile_maps_all_declarative_keys_and_btrfs(self):
        payload = sb.profile_defaults("custom")
        payload.update({
            "mode": "install",
            "app_set": "standard",
            "window_layout": "stacked",
            "theme": "tokyo-night",
            "dock_style": "spacedock",
            "bar_style": "minimal",
            "file_manager": "thunar",
            "browser": "brave",
            "modules": {
                "phone_companion": True,
                "android_apps": True,
                "windows_apps": True,
                "local_ai": True,
                "ai_window": False,
                "developer": True,
                "office": False,
                "media": True,
                "antivirus": "light",
                "enterprise": True,
            },
        })
        payload["install"].update({
            "disk": "/dev/fakedisk0",
            "encrypt": True,
            "filesystem": "btrfs",
            "realname": "Custom User",
            "username": "customuser",
            "hostname": "custom-box",
            "password": "custom-luks-password",
            "keyboard": "us",
            "timezone": "America/New_York",
        })
        res, cfg = self._run_apply(payload)
        self.assertEqual(res.returncode, 0, res.stderr)
        self.assertEqual(cfg["keyboard"]["layout"], "us")
        self.assertEqual(cfg["timezone"], "America/New_York")
        self.assertIn("config", cfg["storage"])
        # btrfs-layout.sh is late-commands[0], setup-choices is late-commands[1]
        self.assertIn("btrfs-layout.sh", cfg["late-commands"][0])
        choices_cmd = cfg["late-commands"][1]
        self.assertIn("SET=standard\\n", choices_cmd)
        self.assertIn("FILES=thunar\\n", choices_cmd)
        self.assertIn("BROWSER=brave\\n", choices_cmd)
        self.assertIn("WINDOW_LAYOUT=stacked\\n", choices_cmd)
        self.assertIn("THEME=tokyo-night\\n", choices_cmd)
        for addon in ("ai", "dev", "media", "phone", "android", "winapp", "enterprise", "malware-light"):
            self.assertIn(addon, choices_cmd)

        decl = _extract_setup_choices_json(choices_cmd)
        self.assertEqual(decl["window_layout"], "stacked")
        self.assertEqual(decl["theme"], "tokyo-night")
        self.assertEqual(decl["file_manager"], "thunar")
        self.assertEqual(decl["browser"], "brave")
        self.assertTrue(decl["modules"]["phone_companion"])
        self.assertTrue(decl["modules"]["android_apps"])
        self.assertTrue(decl["modules"]["windows_apps"])
        self.assertEqual(decl["modules"]["antivirus"], "light")
        self.assertNotIn("custom-luks-password", json.dumps(decl))


class SetupGuiCliAndLauncherTests(unittest.TestCase):
    def test_emit_json_and_dry_run_customize_cli(self):
        with tempfile.TemporaryDirectory(prefix="obuntu-setup-cli-") as td:
            out_json = pathlib.Path(td) / "choices.json"
            res = subprocess.run(
                [
                    sys.executable, str(SETUP_GUI_BIN),
                    "--emit-json", "--profile", "custom",
                    "--layout", "master", "--files", "thunar", "--browser", "ladybird",
                    "--theme", "nord", "--phone", "--android", "--antivirus", "light",
                    "--output", str(out_json),
                ],
                capture_output=True,
                text=True,
                check=True,
            )
            self.assertEqual(res.returncode, 0)
            doc = json.loads(out_json.read_text(encoding="utf-8"))
            self.assertEqual(doc["window_layout"], "master")
            self.assertEqual(doc["file_manager"], "thunar")
            self.assertEqual(doc["browser"], "ladybird")
            self.assertEqual(doc["theme"], "nord")
            self.assertTrue(doc["modules"]["phone_companion"])
            self.assertTrue(doc["modules"]["android_apps"])
            self.assertEqual(doc["modules"]["antivirus"], "light")

            apply_res = subprocess.run(
                [sys.executable, str(SETUP_GUI_BIN), "--apply", str(out_json), "--dry-run"],
                capture_output=True,
                text=True,
                check=True,
            )
            plan = json.loads(apply_res.stdout)
            self.assertTrue(plan["ok"])
            self.assertEqual(plan["action"], "dry_run_customize")
            flat_cmds = [" ".join(c) for c in plan["commands"]]
            self.assertTrue(any("obuntu-theme-set nord" in c for c in flat_cmds))
            self.assertTrue(any("obuntu-apps-setup system" in c and "--addons phone,android,malware-light" in c for c in flat_cmds))
            self.assertTrue(any("--window-layout master" in c for c in flat_cmds))

    def test_state_endpoint_loads_themes_and_profiles(self):
        env = dict(os.environ, OBUNTU_TESTING="1", OBUNTU_INSTALLER_FAKE_DISKS="/dev/fakedisk0|512 GB Fake")
        res = subprocess.run(
            [sys.executable, str(SETUP_GUI_BIN), "--state", "--install"],
            env=env,
            capture_output=True,
            text=True,
            check=True,
        )
        state = json.loads(res.stdout)
        self.assertEqual(state["mode"], "install")
        self.assertGreaterEqual(len(state["themes"]), 27)
        self.assertEqual(state["disks"][0]["path"], "/dev/fakedisk0")
        self.assertFalse(state["choices"]["modules"]["phone_companion"])

        # Both SpaceDock themes appear prominently at the top of the theme picker with accurate swatches
        top_ids = [t["id"] for t in state["themes"][:3]]
        self.assertIn("obuntu-spacedock-dark", top_ids)
        self.assertIn("obuntu-spacedock-light", top_ids)
        by_id = {t["id"]: t for t in state["themes"]}
        sd_light = by_id["obuntu-spacedock-light"]
        sd_dark = by_id["obuntu-spacedock-dark"]
        self.assertEqual(sd_light["name"], "Obuntu SpaceDock Light")
        self.assertEqual(sd_light["appearance"], "light")
        self.assertEqual(sd_light["bg"], "#fffaf0")
        self.assertEqual(sd_light["accent"], "#b33d0c")
        self.assertEqual(sd_dark["name"], "Obuntu SpaceDock Dark")
        self.assertEqual(sd_dark["appearance"], "dark")
        self.assertEqual(sd_dark["bg"], "#0d141e")
        self.assertEqual(sd_dark["accent"], "#e87335")

        # SpaceDock dock style description highlights Obuntu features
        dock_meta = {d["id"]: d for d in state["dock_styles"]}
        self.assertIn("live window previews", dock_meta["spacedock"]["hint"])
        self.assertIn("Obuntu theme sync", dock_meta["spacedock"]["hint"])

    def test_spacedock_dry_run_enables_previews(self):
        choices = sb.profile_defaults("custom")
        choices["dock_style"] = "spacedock"
        choices["theme"] = "obuntu-spacedock-dark"
        plan = sb.apply_choices(choices, mode="customize", dry_run=True)
        self.assertTrue(plan["ok"])
        flat_cmds = [" ".join(c) for c in plan["commands"]]
        self.assertIn("obuntu-dock set style spacedock", flat_cmds)
        self.assertIn("obuntu-dock set previews on", flat_cmds)
        self.assertIn("obuntu-theme-set obuntu-spacedock-dark", flat_cmds)

    def test_spacedock_app_window_preview_parity_and_system_flag(self):
        pv = (ROOT / "overlay/usr/share/obuntu/quickshell/spacedock/AppWindowPreview.qml").read_text(encoding="utf-8")
        for token in (
            "Qt.MiddleButton",
            "launchNewWindow",
            "spacedock.launchApp",
            "obuntu-launch",
            "Qt.Key_Left",
            "Qt.Key_Right",
            "Qt.Key_Return",
            "Qt.Key_Enter",
            "Qt.Key_Delete",
            "Qt.Key_Escape",
            "teams",
            "thunderbird",
            "bitwarden",
            "ScreencopyView",
        ):
            self.assertIn(token, pv, f"AppWindowPreview.qml missing {token}")

        # Verify obuntu-spacedock install --system installs to target cleanly
        sd_bin = ROOT / "overlay/usr/local/bin/obuntu-spacedock"
        with tempfile.TemporaryDirectory(prefix="obuntu-sd-sys-") as td:
            td_p = pathlib.Path(td)
            src = td_p / "src"
            src.mkdir()
            (src / "manifest.json").write_text(json.dumps({
                "schemaVersion": 1, "id": "priard.spacedock", "name": "Spacedock", "version": "0.13.2",
            }), encoding="utf-8")
            for f in ("Spacedock.qml", "DockWindow.qml", "Model.js"):
                (src / f).write_text("// stub\n", encoding="utf-8")
            dst = td_p / "sys/upstream"
            env = dict(os.environ, OBUNTU_SPACEDOCK_DIR=str(dst), HOME=str(td_p / "home"))
            (td_p / "home").mkdir()
            res = subprocess.run(
                [sys.executable, str(sd_bin), "install", "--system", "--source", str(src), "--json"],
                env=env,
                capture_output=True,
                text=True,
                check=True,
            )
            payload = json.loads(res.stdout)
            self.assertTrue(payload["ok"])
            self.assertEqual(payload["path"], str(dst))
            self.assertTrue((dst / "Spacedock.qml").is_file())

    def test_installer_gui_hook_switches_between_wayland_and_tui(self):
        with tempfile.TemporaryDirectory(prefix="obuntu-hook-test-") as td:
            td_p = pathlib.Path(td)
            fake_bin = td_p / "bin"
            fake_bin.mkdir()
            log = td_p / "invoked.log"

            for name in ("qs", "fake-gui", "fake-tui"):
                p = fake_bin / name
                p.write_text(f"#!/usr/bin/env bash\necho '{name}:' \"$*\" >> '{log}'\n", encoding="utf-8")
                p.chmod(stat.S_IRWXU)

            base_env = {
                "PATH": f"{fake_bin}:/usr/bin:/bin",
                "OBUNTU_SETUP_GUI_BIN": str(fake_bin / "fake-gui"),
                "OBUNTU_TUI_INSTALLER": str(fake_bin / "fake-tui"),
            }

            # 1. No WAYLAND_DISPLAY -> transparent TUI fallback
            subprocess.run(["bash", str(INSTALLER_GUI_HOOK), "--dry-run"], env=base_env, check=True)
            self.assertIn("fake-tui: --dry-run", log.read_text(encoding="utf-8"))

            # 2. Active WAYLAND_DISPLAY -> launches graphical installer (--install)
            log.write_text("", encoding="utf-8")
            wl_env = dict(base_env, WAYLAND_DISPLAY="wayland-1")
            subprocess.run(["bash", str(INSTALLER_GUI_HOOK), "--dry-run"], env=wl_env, check=True)
            self.assertIn("fake-gui: --install --dry-run", log.read_text(encoding="utf-8"))

            # 3. Forced TUI even with WAYLAND_DISPLAY -> falls back to TUI
            log.write_text("", encoding="utf-8")
            force_env = dict(wl_env, OBUNTU_INSTALLER_FORCE_TUI="1")
            subprocess.run(["bash", str(INSTALLER_GUI_HOOK)], env=force_env, check=True)
            self.assertIn("fake-tui:", log.read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
