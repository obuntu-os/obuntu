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
INSTALLER_LAUNCH = ROOT / "iso/installer/launch.sh"
INSTALLER_GUI_HOOK = ROOT / "iso/installer/obuntu-installer-gui"
GRUB_CFG = ROOT / "iso/grub/grub.cfg"
PROVISIONER = ROOT / "scripts/install-obuntu-overlay.sh"
APPS_SETUP = ROOT / "overlay/usr/local/bin/obuntu-apps-setup"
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

    def test_install_alongside_choice_and_state(self):
        """Keeping Windows: only on request, never with Btrfs, and an unknown mode is an error, not an erase."""
        self.assertEqual(sb.profile_defaults("bare")["install"]["install_mode"], "erase")
        raw = {"install": {"disk": "/dev/fakedisk0", "username": "dual", "password": "x", "install_mode": "alongside"}}
        c = sb.normalize_choices(raw, mode="install")
        self.assertEqual(c["install"]["install_mode"], "alongside")
        self.assertEqual(sb.validate_install_fields(c), [])
        self.assertIn("Alongside existing systems (free space only)", [r["value"] for r in sb.summarize_choices(c, mode="install")])
        c["install"]["filesystem"] = "btrfs"
        self.assertTrue(any("Btrfs" in e for e in sb.validate_install_fields(c)))
        raw["install"]["install_mode"] = "alongsid"
        with self.assertRaises(ValueError):
            sb.normalize_choices(raw, mode="install")
        # A drive that can't be read is never offered for sharing.
        self.assertFalse(sb.alongside_info("/dev/does-not-exist")["available"])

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

            empty_dri = td_p / "empty-dri"
            empty_dri.mkdir()
            cmdline = td_p / "cmdline"
            cmdline.write_text("BOOT_IMAGE=/casper/vmlinuz autoinstall\n", encoding="utf-8")

            base_env = {
                "PATH": f"{fake_bin}:/usr/bin:/bin",
                "OBUNTU_SETUP_GUI_BIN": str(fake_bin / "fake-gui"),
                "OBUNTU_TUI_INSTALLER": str(fake_bin / "fake-tui"),
                "OBUNTU_DRI_DIR": str(empty_dri),
                "OBUNTU_RUN_DIR": str(td_p / "run"),
                "OBUNTU_ISO_ROOT": str(td_p / "empty-iso"),
                "OBUNTU_CMDLINE_FILE": str(cmdline),
            }

            # 1. No WAYLAND_DISPLAY and no DRM device -> transparent TUI fallback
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

    def _make_mock_iso(self, root: pathlib.Path) -> pathlib.Path:
        iso = root / "cdrom"
        ov = iso / "obuntu-overlay"
        (ov / "usr/local/bin").mkdir(parents=True)
        (ov / "usr/local/lib/obuntu/installer").mkdir(parents=True)
        (ov / "usr/share/obuntu/quickshell").mkdir(parents=True)
        (ov / "usr/share/obuntu/themes/obuntu-spacedock-dark").mkdir(parents=True)
        gui_stub = ov / "usr/local/bin/obuntu-setup-gui"
        gui_stub.write_text("#!/usr/bin/env bash\necho staged-gui\n", encoding="utf-8")
        gui_stub.chmod(stat.S_IRWXU)
        (ov / "usr/local/lib/obuntu/installer/setup_backend.py").write_text("# stub\n", encoding="utf-8")
        (ov / "usr/share/obuntu/quickshell/setup-gui.qml").write_text("// stub\n", encoding="utf-8")
        (ov / "usr/share/obuntu/themes/obuntu-spacedock-dark/colors.toml").write_text("[colors]\nbg=\"#0d141e\"\n", encoding="utf-8")
        return iso

    def test_installer_gui_live_iso_stages_overlay_and_launches_cage(self):
        with tempfile.TemporaryDirectory(prefix="obuntu-cage-test-") as td:
            td_p = pathlib.Path(td)
            iso = self._make_mock_iso(td_p)
            font = iso / "obuntu-overlay/usr/local/share/fonts/NerdFonts/SymbolsNerdFontMono-Regular.ttf"
            font.parent.mkdir(parents=True)
            font.write_bytes(b"font")
            dri = td_p / "dri"
            dri.mkdir()
            (dri / "card0").write_text("", encoding="utf-8")
            cmdline = td_p / "cmdline"
            cmdline.write_text("autoinstall\n", encoding="utf-8")

            fake_bin = td_p / "bin"
            fake_bin.mkdir()
            cage_log = td_p / "cage.log"
            tui_log = td_p / "tui.log"

            qs = fake_bin / "qs"
            qs.write_text("#!/usr/bin/env bash\nexit 0\n", encoding="utf-8")
            qs.chmod(stat.S_IRWXU)

            fake_tui = fake_bin / "fake-tui"
            fake_tui.write_text(f"#!/usr/bin/env bash\necho 'tui:' \"$*\" >> '{tui_log}'\n", encoding="utf-8")
            fake_tui.chmod(stat.S_IRWXU)

            cage = fake_bin / "cage"
            cage.write_text(
                "#!/usr/bin/env bash\n"
                f"cat <<EOF > '{cage_log}'\n"
                "ARGS=$*\n"
                "PYTHONPATH=${PYTHONPATH:-}\n"
                "OBUNTU_SETUP_QML=${OBUNTU_SETUP_QML:-}\n"
                "OBUNTU_THEMES_DIR=${OBUNTU_THEMES_DIR:-}\n"
                "OBUNTU_TUI_INSTALLER=${OBUNTU_TUI_INSTALLER:-}\n"
                "XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-}\n"
                "FONT=$(ls \"${XDG_DATA_HOME:-/none}/fonts\" 2>/dev/null || true)\n"
                "XDG_MODE=$(stat -c %a \"${XDG_RUNTIME_DIR}\" 2>/dev/null || true)\n"
                "QT_QPA_PLATFORM=${QT_QPA_PLATFORM:-}\n"
                "WLR_LIBINPUT_NO_DEVICES=${WLR_LIBINPUT_NO_DEVICES:-}\n"
                "EOF\n"
                "case \"${MOCK_CAGE_BEHAVIOR:-done}\" in\n"
                "  done) echo ok > \"${OBUNTU_INSTALLER_DONE_MARKER}\"; exit 0 ;;\n"
                "  classic) echo classic > \"${OBUNTU_INSTALLER_CLASSIC_MARKER}\"; exit 0 ;;\n"
                "  incomplete) exit 0 ;;\n"
                "  fail) exit 1 ;;\n"
                "esac\n",
                encoding="utf-8",
            )
            cage.chmod(stat.S_IRWXU)

            run_dir = td_p / "run"
            env = {
                "PATH": f"{fake_bin}:/usr/bin:/bin",
                "OBUNTU_ISO_ROOT": str(iso),
                "OBUNTU_RUN_DIR": str(run_dir),
                "OBUNTU_DRI_DIR": str(dri),
                "OBUNTU_CMDLINE_FILE": str(cmdline),
                "OBUNTU_TUI_INSTALLER": str(fake_tui),
                "MOCK_CAGE_BEHAVIOR": "done",
            }

            # 1. Happy path: stages overlay, runs `cage -s -- .../obuntu-setup-gui --install`, skips TUI
            subprocess.run(["bash", str(INSTALLER_GUI_HOOK)], env=env, check=True)
            logged = cage_log.read_text(encoding="utf-8")
            self.assertIn(f"ARGS=-s -- {run_dir}/stage/usr/local/bin/obuntu-setup-gui --install", logged)
            self.assertIn(f"PYTHONPATH={run_dir}/stage/usr/local/lib/obuntu", logged)
            self.assertIn(f"OBUNTU_SETUP_QML={run_dir}/stage/usr/share/obuntu/quickshell/setup-gui.qml", logged)
            self.assertIn(f"OBUNTU_THEMES_DIR={run_dir}/stage/usr/share/obuntu/themes", logged)
            self.assertIn(f"OBUNTU_TUI_INSTALLER={fake_tui}", logged)
            self.assertIn(f"XDG_RUNTIME_DIR={run_dir}/xdg", logged)
            self.assertIn("XDG_MODE=700", logged)
            self.assertIn("FONT=SymbolsNerdFontMono-Regular.ttf", logged, "the wizard's icons need the symbol font")
            self.assertIn("QT_QPA_PLATFORM=wayland", logged)
            self.assertIn("WLR_LIBINPUT_NO_DEVICES=1", logged)
            self.assertFalse(tui_log.exists(), "TUI fallback should not run after GUI succeeded")

            # 2. Classic installer chosen inside GUI -> exits 0 without falling back to TUI
            subprocess.run(["bash", str(INSTALLER_GUI_HOOK)], env=dict(env, MOCK_CAGE_BEHAVIOR="classic"), check=True)
            self.assertFalse(tui_log.exists(), "TUI fallback should not run when Classic installer was selected")

            # 3. Cage exits without completion marker -> transparently falls back to TUI
            subprocess.run(["bash", str(INSTALLER_GUI_HOOK)], env=dict(env, MOCK_CAGE_BEHAVIOR="incomplete"), check=True)
            self.assertTrue(tui_log.exists() and "tui:" in tui_log.read_text(encoding="utf-8"))

            # 4. Cage fails to start -> transparently falls back to TUI
            tui_log.unlink()
            subprocess.run(["bash", str(INSTALLER_GUI_HOOK)], env=dict(env, MOCK_CAGE_BEHAVIOR="fail"), check=True)
            self.assertTrue(tui_log.exists() and "tui:" in tui_log.read_text(encoding="utf-8"))

    def test_installer_gui_offline_bootstrap_uses_temp_file_sources(self):
        with tempfile.TemporaryDirectory(prefix="obuntu-offline-apt-") as td:
            td_p = pathlib.Path(td)
            iso = self._make_mock_iso(td_p)
            (iso / "obuntu-offline/dists/resolute").mkdir(parents=True)
            (iso / "obuntu-offline/dists/resolute/InRelease").write_text("stub\n", encoding="utf-8")
            (iso / "obuntu-repo/dists/resolute").mkdir(parents=True)
            (iso / "obuntu-repo/dists/resolute/InRelease").write_text("stub\n", encoding="utf-8")
            (iso / "obuntu-repo/obuntu-archive-keyring.gpg").write_text("stub-key\n", encoding="utf-8")

            dri = td_p / "dri"
            dri.mkdir()
            (dri / "card0").write_text("", encoding="utf-8")
            cmdline = td_p / "cmdline"
            cmdline.write_text("autoinstall\n", encoding="utf-8")

            fake_bin = td_p / "bin"
            fake_bin.mkdir()
            apt_log = td_p / "apt.log"
            cage_ran = td_p / "cage.ran"

            # Put mock apt-get that logs commands and materializes cage + qs into fake_bin
            mock_apt = fake_bin / "apt-get"
            mock_apt.write_text(
                "#!/usr/bin/env bash\n"
                f"echo \"$*\" >> '{apt_log}'\n"
                "if [[ \"$*\" == *'install'* && \"$*\" == *'cage'* ]]; then\n"
                f"  printf '#!/usr/bin/env bash\\necho ok > \"${{OBUNTU_INSTALLER_DONE_MARKER}}\"\\necho \"$*\" > \"{cage_ran}\"\\n' > '{fake_bin}/cage'\n"
                f"  printf '#!/usr/bin/env bash\\nexit 0\\n' > '{fake_bin}/qs'\n"
                f"  chmod +x '{fake_bin}/cage' '{fake_bin}/qs'\n"
                "fi\n"
                "exit 0\n",
                encoding="utf-8",
            )
            mock_apt.chmod(stat.S_IRWXU)

            # Minimal clean PATH containing only fake_bin + coreutils symlinks so host cage/qs aren't seen
            clean_bin = td_p / "sysbin"
            clean_bin.mkdir()
            for tool in ("bash", "sh", "dirname", "readlink", "grep", "mkdir", "cp", "chmod", "rm", "cat", "env"):
                found = shutil.which(tool)
                if found:
                    os.symlink(found, clean_bin / tool)

            run_dir = td_p / "run"
            env = {
                "PATH": f"{fake_bin}:{clean_bin}",
                "OBUNTU_ISO_ROOT": str(iso),
                "OBUNTU_RUN_DIR": str(run_dir),
                "OBUNTU_DRI_DIR": str(dri),
                "OBUNTU_CMDLINE_FILE": str(cmdline),
            }
            subprocess.run(["bash", str(INSTALLER_GUI_HOOK)], env=env, check=True)
            apt_calls = apt_log.read_text(encoding="utf-8")
            self.assertIn(f"Dir::Etc::sourcelist={run_dir}/apt/sources.list", apt_calls)
            self.assertIn(f"Dir::Etc::sourceparts={run_dir}/apt/sources.list.d", apt_calls)
            self.assertIn("cage quickshell qt6-wayland", apt_calls)
            sources_txt = (run_dir / "apt/sources.list.d/obuntu-live-gui.sources").read_text(encoding="utf-8")
            self.assertIn(f"URIs: file:{iso}/obuntu-repo", sources_txt)
            self.assertIn(f"URIs: file:{iso}/obuntu-offline", sources_txt)
            self.assertTrue(cage_ran.is_file(), "cage should launch after offline apt bootstrap")

    def test_launch_sh_iso_graphical_tui_classic_and_fallback(self):
        with tempfile.TemporaryDirectory(prefix="obuntu-launch-test-") as td:
            td_p = pathlib.Path(td)
            iso = self._make_mock_iso(td_p)
            src_inst_dir = td_p / "src-installer"
            src_inst_dir.mkdir()
            shutil.copy2(INSTALLER_LAUNCH, src_inst_dir / "launch.sh")

            events = td_p / "events.log"
            # Mock GUI launcher & TUI installer inside src_inst_dir (copied into RUN_DIR by launch.sh)
            gui_stub = src_inst_dir / "obuntu-installer-gui"
            gui_stub.write_text(
                "#!/usr/bin/env bash\n"
                f"echo 'gui-start' >> '{events}'\n"
                "case \"${MOCK_GUI_RESULT:-done}\" in\n"
                "  done) echo ok > \"${OBUNTU_INSTALLER_DONE_MARKER}\"; exit 0 ;;\n"
                "  fail) exit 75 ;;\n"
                "esac\n",
                encoding="utf-8",
            )
            gui_stub.chmod(stat.S_IRWXU)

            tui_stub = src_inst_dir / "obuntu-installer"
            tui_stub.write_text(f"#!/usr/bin/env bash\necho 'tui-start' >> '{events}'\n", encoding="utf-8")
            tui_stub.chmod(stat.S_IRWXU)

            fake_bin = td_p / "bin"
            fake_bin.mkdir()
            openvt_log = td_p / "openvt.log"
            openvt = fake_bin / "openvt"
            openvt.write_text(
                "#!/usr/bin/env bash\n"
                f"echo \"openvt $*\" >> '{openvt_log}'\n"
                "while [[ $# -gt 0 && \"$1\" != '--' ]]; do shift; done\n"
                "shift\n"
                "exec \"$@\"\n",
                encoding="utf-8",
            )
            openvt.chmod(stat.S_IRWXU)
            chvt = fake_bin / "chvt"
            chvt.write_text(f"#!/usr/bin/env bash\necho \"chvt $*\" >> '{openvt_log}'\n", encoding="utf-8")
            chvt.chmod(stat.S_IRWXU)

            tty_dev = td_p / "tty8"
            tty_dev.write_text("", encoding="utf-8")
            dri = td_p / "dri"
            dri.mkdir()
            (dri / "card0").write_text("", encoding="utf-8")
            empty_dri = td_p / "empty-dri"
            empty_dri.mkdir()
            cmdline = td_p / "cmdline"
            run_dir = td_p / "run"

            base_env = {
                "PATH": f"{fake_bin}:/usr/bin:/bin",
                "OBUNTU_ISO_ROOT": str(iso),
                "OBUNTU_RUN_DIR": str(run_dir),
                "OBUNTU_DRI_DIR": str(dri),
                "OBUNTU_TTY_DEV": str(tty_dev),
                "OBUNTU_CMDLINE_FILE": str(cmdline),
            }

            # 1. Default boot with /dev/dri/card0 & EMPTY WAYLAND_DISPLAY -> stages overlay & runs GUI on VT8
            cmdline.write_text("autoinstall\n", encoding="utf-8")
            subprocess.run(["sh", str(src_inst_dir / "launch.sh")], env=dict(base_env, MOCK_GUI_RESULT="done"), check=True)
            self.assertTrue((run_dir / "stage/usr/local/bin/obuntu-setup-gui").is_file())
            self.assertTrue((run_dir / "stage/usr/share/obuntu/quickshell/setup-gui.qml").is_file())
            self.assertEqual(events.read_text(encoding="utf-8").strip().splitlines(), ["gui-start"])
            self.assertIn("openvt -c 8 -f -s -w --", openvt_log.read_text(encoding="utf-8"))
            self.assertIn("chvt 1", openvt_log.read_text(encoding="utf-8"))

            # 2. GUI fails (exit 75) -> seamlessly falls back to TUI on VT8
            events.write_text("", encoding="utf-8")
            subprocess.run(["sh", str(src_inst_dir / "launch.sh")], env=dict(base_env, MOCK_GUI_RESULT="fail"), check=True)
            self.assertEqual(events.read_text(encoding="utf-8").strip().splitlines(), ["gui-start", "tui-start"])

            # 3. obuntu.installer=tui -> runs TUI directly even when /dev/dri/card0 exists
            events.write_text("", encoding="utf-8")
            cmdline.write_text("autoinstall obuntu.installer=tui\n", encoding="utf-8")
            subprocess.run(["sh", str(src_inst_dir / "launch.sh")], env=base_env, check=True)
            self.assertEqual(events.read_text(encoding="utf-8").strip().splitlines(), ["tui-start"])

            # 4. obuntu.installer=classic -> skips both GUI and TUI
            events.write_text("", encoding="utf-8")
            cmdline.write_text("autoinstall obuntu.installer=classic\n", encoding="utf-8")
            subprocess.run(["sh", str(src_inst_dir / "launch.sh")], env=base_env, check=True)
            self.assertEqual(events.read_text(encoding="utf-8").strip(), "")

            # 5. No DRM card -> skips GUI and runs TUI
            events.write_text("", encoding="utf-8")
            cmdline.write_text("autoinstall\n", encoding="utf-8")
            subprocess.run(["sh", str(src_inst_dir / "launch.sh")], env=dict(base_env, OBUNTU_DRI_DIR=str(empty_dri)), check=True)
            self.assertEqual(events.read_text(encoding="utf-8").strip().splitlines(), ["tui-start"])

    def test_grub_cfg_has_graphical_tui_classic_and_recovery(self):
        cfg = GRUB_CFG.read_text(encoding="utf-8")
        entries = re.findall(r'menuentry\s+"([^"]+)"', cfg)
        self.assertGreaterEqual(len(entries), 4, f"Expected >=4 GRUB menu entries, got: {entries}")
        self.assertEqual(
            entries[0],
            "Install Obuntu (Graphical Setup — Ubuntu 26.04.1 LTS + Hyprland + LUKS2 + CE+)",
        )
        self.assertEqual(entries[1], "Install Obuntu (Text / TUI installer — serial & low-RAM)")
        self.assertEqual(entries[2], "Install Obuntu (classic Ubuntu installer: manual partitioning, dual boot)")
        self.assertIn("Recovery", entries[3])
        self.assertIn("obuntu.installer=tui", cfg)
        self.assertIn("obuntu.installer=classic", cfg)

    def test_cage_in_offline_pool_only_not_target_core(self):
        all_pkgs = subprocess.check_output(
            ["bash", str(PROVISIONER), "--print-packages", "amd64", "all", "all"], text=True
        ).splitlines()
        core_pkgs = subprocess.check_output(
            ["bash", str(PROVISIONER), "--print-packages", "amd64", "all", "core"], text=True
        ).splitlines()
        extras_pkgs = subprocess.check_output(
            ["bash", str(PROVISIONER), "--print-packages", "amd64", "all", "extras"], text=True
        ).splitlines()
        live_gui_pkgs = subprocess.check_output(
            ["bash", str(PROVISIONER), "--print-packages", "amd64", "all", "live-gui"], text=True
        ).splitlines()

        self.assertIn("cage", all_pkgs)
        self.assertIn("cage", live_gui_pkgs)
        self.assertNotIn("cage", core_pkgs, "cage must NOT be installed into the target OS core set")
        self.assertNotIn("cage", extras_pkgs, "cage must NOT be in target extras")
        for req in ("quickshell", "qt6-wayland", "python3"):
            self.assertIn(req, core_pkgs, f"{req} missing from core/offline pool")

    def test_classic_flag_and_install_done_marker_and_wifi(self):
        with tempfile.TemporaryDirectory(prefix="obuntu-markers-") as td:
            td_p = pathlib.Path(td)
            classic_m = td_p / "gui-classic"
            subprocess.run(
                [sys.executable, str(SETUP_GUI_BIN), "--classic"],
                env=dict(os.environ, OBUNTU_INSTALLER_CLASSIC_MARKER=str(classic_m)),
                check=True,
            )
            self.assertTrue(classic_m.is_file())

            # Fake installer that inspects JSON (including Wi-Fi fields) and succeeds
            seen_json = td_p / "seen.json"
            fake_inst = td_p / "fake-installer"
            fake_inst.write_text(
                f"#!/usr/bin/env bash\ncp \"$2\" '{seen_json}'\nexit 0\n",
                encoding="utf-8",
            )
            fake_inst.chmod(stat.S_IRWXU)

            done_m = td_p / "gui-done"
            choices = sb.profile_defaults("bare")
            choices["mode"] = "install"
            choices["install"].update({
                "disk": "/dev/fakedisk0",
                "username": "ada",
                "hostname": "ada-box",
                "password": "secret-password",
                "wifi_iface": "wlan0",
                "wifi_ssid": "OfficeNet",
                "wifi_password": "wifi-secret",
            })
            old_env = os.environ.get("OBUNTU_INSTALLER_DONE_MARKER")
            os.environ["OBUNTU_INSTALLER_DONE_MARKER"] = str(done_m)
            try:
                res = sb.apply_choices(choices, mode="install", dry_run=False, installer_path=str(fake_inst))
            finally:
                if old_env is None:
                    os.environ.pop("OBUNTU_INSTALLER_DONE_MARKER", None)
                else:
                    os.environ["OBUNTU_INSTALLER_DONE_MARKER"] = old_env

            self.assertTrue(res["ok"], res)
            self.assertTrue(done_m.is_file(), "install apply should write OBUNTU_INSTALLER_DONE_MARKER")
            passed = json.loads(seen_json.read_text(encoding="utf-8"))
            self.assertEqual(passed["install"]["wifi_iface"], "wlan0")
            self.assertEqual(passed["install"]["wifi_ssid"], "OfficeNet")
            self.assertEqual(passed["install"]["wifi_password"], "wifi-secret")

    def test_apps_setup_install_system_preseeds_user_and_skel(self):
        with tempfile.TemporaryDirectory(prefix="obuntu-preseed-") as td:
            td_p = pathlib.Path(td)
            user_home = td_p / "home/ada"
            skel_dir = td_p / "etc/skel"
            user_home.mkdir(parents=True)
            skel_dir.mkdir(parents=True)

            choices_file = td_p / "setup-choices"
            choices_file.write_text(
                "SET=bare\nFILES=flea\nBROWSER=none\nADDONS=\nASKED=installer\n"
                "PROFILE=custom\nWINDOW_LAYOUT=stacked\nTHEME=obuntu-spacedock-dark\n"
                "DOCK_STYLE=spacedock\nBAR_STYLE=minimal\n",
                encoding="utf-8",
            )

            mock_bin = td_p / "mockbin"
            mock_bin.mkdir()
            for name in ("apt-get", "obuntu-spacedock"):
                p = mock_bin / name
                p.write_text("#!/usr/bin/env bash\nexit 0\n", encoding="utf-8")
                p.chmod(stat.S_IRWXU)
            mock_dpkg = mock_bin / "dpkg-query"
            mock_dpkg.write_text(
                "#!/usr/bin/env bash\n"
                "echo 'ii '\n"
                "exit 0\n",
                encoding="utf-8",
            )
            mock_dpkg.chmod(stat.S_IRWXU)

            env = {
                "PATH": f"{mock_bin}:{ROOT / 'overlay/usr/local/bin'}:/usr/bin:/bin",
                "HOME": str(td_p / "root-home"),
                "OBUNTU_SETUP_CHOICES": str(choices_file),
                "OBUNTU_PENDING_FILE": str(td_p / "pending"),
                "OBUNTU_APPS_INCOMPLETE": str(td_p / "incomplete"),
                "OBUNTU_SYS_MIMEAPPS": str(td_p / "mimeapps.list"),
                "OBUNTU_THEMES_DIR": str(ROOT / "overlay/usr/share/obuntu/themes"),
                "OBUNTU_PRESEED_HOMES": str(user_home),
                "OBUNTU_SKEL_DIR": str(skel_dir),
                "OBUNTU_TEST_ALLOW_NONROOT": "1",
            }
            (td_p / "root-home").mkdir()
            res = subprocess.run(
                ["bash", str(APPS_SETUP), "install-system"],
                env=env,
                capture_output=True,
                text=True,
            )
            self.assertEqual(res.returncode, 0, f"install-system failed:\n{res.stdout}\n{res.stderr}")

            # Verify target user home is pre-seeded for immediate first-boot desktop
            self.assertEqual((user_home / ".config/obuntu/window-layout").read_text(encoding="utf-8").strip(), "stacked")
            wl_conf = (user_home / ".config/obuntu/window-layout.conf").read_text(encoding="utf-8")
            self.assertIn("# obuntu-layout: stacked", wl_conf)

            dock_cfg = json.loads((user_home / ".config/obuntu/dock-settings.json").read_text(encoding="utf-8"))
            self.assertEqual(dock_cfg["style"], "spacedock")
            self.assertEqual(dock_cfg["autohide"], "off")
            self.assertEqual(dock_cfg["previews"], "on")

            bar_cfg = json.loads((user_home / ".config/obuntu/bar.json").read_text(encoding="utf-8"))
            self.assertTrue(bar_cfg["visible"])
            self.assertEqual(bar_cfg["date"], "short")
            self.assertFalse(bar_cfg["battery_pct"])

            self.assertEqual(
                (user_home / ".local/state/obuntu/current-theme").read_text(encoding="utf-8").strip(),
                "obuntu-spacedock-dark",
            )
            shell_theme = json.loads((user_home / ".config/obuntu/current/shell.json").read_text(encoding="utf-8"))
            self.assertEqual(shell_theme["name"], "obuntu-spacedock-dark")
            self.assertTrue((user_home / ".local/state/obuntu/apps-setup-asked").is_file())

            # Verify /etc/skel fallback is also pre-seeded
            self.assertEqual((skel_dir / ".config/obuntu/window-layout").read_text(encoding="utf-8").strip(), "stacked")
            skel_dock = json.loads((skel_dir / ".config/obuntu/dock-settings.json").read_text(encoding="utf-8"))
            self.assertEqual(skel_dock["style"], "spacedock")
            self.assertEqual(skel_dock["previews"], "on")
            self.assertTrue((skel_dir / ".local/state/obuntu/apps-setup-asked").is_file())

    def test_optional_file_manager_none_and_flea_recommended(self):
        state = json.loads(subprocess.check_output([sys.executable, str(SETUP_GUI_BIN), "--state"], text=True))
        fms = {f["id"]: f for f in state["file_managers"]}
        self.assertEqual(set(fms.keys()), {"flea", "thunar", "none"})
        self.assertEqual(fms["flea"]["badge"], "Recommended")

        # Emit JSON with --files none and dry-run through obuntu-apps-setup
        emitted = json.loads(
            subprocess.check_output(
                [sys.executable, str(SETUP_GUI_BIN), "--emit-json", "--profile", "bare", "--files", "none"],
                text=True,
            )
        )
        self.assertEqual(emitted["file_manager"], "none")
        res = subprocess.run(
            ["bash", str(APPS_SETUP), "system", "--set", "bare", "--files", "none", "--browser", "none", "--dry-run"],
            capture_output=True,
            text=True,
            check=True,
        )
        self.assertIn("File manager: none", res.stdout)
        self.assertNotIn("Installing file manager: Flea", res.stdout)
        self.assertNotIn("Installing file manager: Thunar", res.stdout)


if __name__ == "__main__":
    unittest.main()
