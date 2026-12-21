"""Hermetic unit tests for obuntu-titlebars and obuntu-capture.

    (cd overlay/usr/local/lib/obuntu && python3 -m unittest -v desktop.titlebars_capture_tests)
"""
from __future__ import annotations

import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402

_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import math
import os
import re
import shutil
import stat
import subprocess
import tempfile
import time
import tomllib
import unittest
from pathlib import Path

OVERLAY = Path(__file__).resolve().parents[4]
BIN = OVERLAY / "local/bin"
COMMON_SH = OVERLAY / "local/lib/obuntu/sh/common.sh"
HYPRLAND_CONF = OVERLAY / "share/obuntu/hypr/hyprland.conf"
THEMES_DIR = OVERLAY / "share/obuntu/themes"
TITLEBARS_BIN = BIN / "obuntu-titlebars"
CAPTURE_BIN = BIN / "obuntu-capture"

FAKE_PNG = b"\x89PNG\r\n\x1a\nFAKEPNGDATA1234567890"
EDITED_PNG = b"\x89PNG\r\n\x1a\nEDITEDPNGDATA987654321"


def _hex_rgb(h: str) -> tuple[int, int, int]:
    h = h.lstrip("#")
    return (int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16))


def _rgb_dist(a: str, b: str) -> float:
    r1, g1, b1 = _hex_rgb(a)
    r2, g2, b2 = _hex_rgb(b)
    return math.sqrt((r1 - r2) ** 2 + (g1 - g2) ** 2 + (b1 - b2) ** 2)


def _wait_for(predicate, timeout: float = 3.0, step: float = 0.05) -> bool:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(step)
    return bool(predicate())


class ObuntuTitlebarsTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.home = self.root / "home"
        self.cfg = self.home / ".config"
        self.obuntu_cfg = self.cfg / "obuntu"
        self.home.mkdir(parents=True)
        self.obuntu_cfg.mkdir(parents=True)
        self.plugin = self.root / "libhyprbars.so"
        self.plugin.write_bytes(b"ELF")

    def tearDown(self):
        self.tmp.cleanup()

    def _env(self) -> dict[str, str]:
        env = os.environ.copy()
        env["HOME"] = str(self.home)
        env["XDG_CONFIG_HOME"] = str(self.cfg)
        env["OBUNTU_TITLEBARS_PLUGIN"] = str(self.plugin)
        env["OBUNTU_COMMON_SH"] = str(COMMON_SH)
        env.pop("HYPRLAND_INSTANCE_SIGNATURE", None)
        return env

    def _run(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [str(TITLEBARS_BIN), *args],
            env=self._env(),
            capture_output=True,
            text=True,
            check=False,
        )

    def _write_theme(self, colors: dict[str, str]):
        cur = self.obuntu_cfg / "current"
        cur.mkdir(parents=True, exist_ok=True)
        (cur / "shell.json").write_text(json.dumps({"name": "test", "colors": colors}))

    def test_default_mode_floating_suppresses_tiled_and_grouped(self):
        self._write_theme({
            "bg": "#080f0d",
            "surface": "#10201a",
            "fg": "#d8f5e5",
            "muted": "#4b7b66",
            "accent": "#00ff9c",
            "accent2": "#00d4ff",
            "cyan": "#00d4ff",
            "red": "#ff4d6d",
            "green": "#00ff9c",
            "yellow": "#ffe66d",
        })
        r = self._run("get")
        self.assertEqual(r.returncode, 0, r.stderr)
        data = json.loads(r.stdout)
        self.assertTrue(data["enabled"])
        self.assertEqual(data["mode"], "floating")

        w = self._run("write")
        self.assertEqual(w.returncode, 0, w.stderr)
        conf = (self.obuntu_cfg / "titlebars.conf").read_text()

        # Readable fg title text + subtle surface tint bar
        self.assertIn("bar_color = rgb(10201a)", conf)
        self.assertIn("col.text = rgb(d8f5e5)", conf)
        self.assertNotIn("col.text = rgb(4b7b66)", conf)

        # Floating-only mode hides bars on tiled windows
        self.assertIn("name = obuntu-no-titlebar-tiled", conf)
        self.assertIn("match:float = false", conf)

        # Grouped windows never get double titlebars
        self.assertIn("name = obuntu-no-titlebar-grouped", conf)
        self.assertIn("match:group = true", conf)

        # Maximise dot and double-click use obuntu-window maximize (no floating fullscreen 1 click-through)
        self.assertIn("on_double_click = obuntu-window maximize", conf)
        self.assertIn("obuntu-window maximize", conf)
        self.assertNotIn("fullscreen 1", conf)

        # CSD / popup classes suppressed
        self.assertIn("dev\\.obuntu\\.float", conf)
        self.assertIn("xdg-desktop-portal-gtk", conf)

    def test_float_dot_distinct_when_accent_equals_green_and_across_all_themes(self):
        # First check the exact reported failure case: hackerman where accent == green == #00ff9c
        self._write_theme({
            "bg": "#080f0d",
            "surface": "#10201a",
            "fg": "#d8f5e5",
            "muted": "#4b7b66",
            "accent": "#00ff9c",
            "accent2": "#00d4ff",
            "cyan": "#00d4ff",
            "red": "#ff4d6d",
            "green": "#00ff9c",
            "yellow": "#ffe66d",
        })
        r = self._run("set", "buttons", "close,minimise,maximise,float")
        self.assertEqual(r.returncode, 0, r.stderr)
        conf = (self.obuntu_cfg / "titlebars.conf").read_text()

        max_m = re.search(r"hyprbars-button = rgb\(([0-9a-fA-F]{6})\).*obuntu-window maximize", conf)
        flt_m = re.search(r"hyprbars-button = rgb\(([0-9a-fA-F]{6})\).*togglefloating", conf)
        self.assertIsNotNone(max_m)
        self.assertIsNotNone(flt_m)
        self.assertNotEqual(max_m.group(1).lower(), flt_m.group(1).lower())
        self.assertGreaterEqual(_rgb_dist(max_m.group(1), flt_m.group(1)), 105)

        # Now verify every packaged Obuntu theme produces a visually distinct float dot
        theme_files = sorted(THEMES_DIR.glob("*/colors.toml"))
        self.assertTrue(theme_files, "expected packaged Obuntu themes")
        for tf in theme_files:
            with tf.open("rb") as f:
                colors = tomllib.load(f)["colors"]
            self._write_theme(colors)
            self.assertEqual(self._run("write").returncode, 0)
            conf = (self.obuntu_cfg / "titlebars.conf").read_text()
            flt = re.search(r"hyprbars-button = rgb\(([0-9a-fA-F]{6})\).*togglefloating", conf)
            self.assertIsNotNone(flt, tf.parent.name)
            for other in ("red", "yellow", "green"):
                self.assertGreaterEqual(
                    _rgb_dist(flt.group(1), colors[other]),
                    105,
                    f"{tf.parent.name}: float #{flt.group(1)} too close to {other} {colors[other]}",
                )

    def test_mode_all_and_off_and_backwards_compat(self):
        # mode = all omits tiled rule but keeps grouped rule
        self.assertEqual(self._run("set", "mode", "all").returncode, 0)
        self.assertEqual(self._run("get", "mode").stdout.strip(), "all")
        self.assertEqual(self._run("get", "enabled").stdout.strip(), "true")
        conf = (self.obuntu_cfg / "titlebars.conf").read_text()
        self.assertIn("match:group = true", conf)
        self.assertNotIn("match:float = false", conf)

        # off / mode off disables plugin
        self.assertEqual(self._run("set", "mode", "off").returncode, 0)
        self.assertEqual(self._run("get", "enabled").stdout.strip(), "false")
        self.assertEqual(self._run("get", "mode").stdout.strip(), "off")
        conf = (self.obuntu_cfg / "titlebars.conf").read_text()
        self.assertNotIn("plugin =", conf)

        # `on` restores floating default cleanly
        self.assertEqual(self._run("on").returncode, 0)
        self.assertEqual(self._run("get", "enabled").stdout.strip(), "true")
        self.assertEqual(self._run("get", "mode").stdout.strip(), "floating")
        conf = (self.obuntu_cfg / "titlebars.conf").read_text()
        self.assertIn("match:float = false", conf)

        # Legacy titlebars.json without mode key remains backwards compatible
        (self.obuntu_cfg / "titlebars.json").write_text(json.dumps({"enabled": False}))
        self.assertEqual(self._run("get", "mode").stdout.strip(), "off")
        self.assertEqual(self._run("get", "enabled").stdout.strip(), "false")

        (self.obuntu_cfg / "titlebars.json").write_text(json.dumps({"enabled": True}))
        self.assertEqual(self._run("get", "mode").stdout.strip(), "floating")
        self.assertEqual(self._run("get", "enabled").stdout.strip(), "true")

    def test_hyprland_groupbar_polished_and_valid_syntax(self):
        text = HYPRLAND_CONF.read_text()
        for expected in (
            "height = 20",
            "font_size = 10",
            "font_family = Inter",
            "gradients = false",
            "rounding = 6",
            "indicator_height = 2",
            "text_color = $ubu_fg",
            "col.active = $ubu_surface",
            "col.inactive = $ubu_bg",
            "gaps_in = 4",
            "gaps_out = 4",
        ):
            self.assertIn(expected, text)

        hyprland = shutil.which("Hyprland")
        if hyprland:
            group_match = re.search(r"group\s*\{.*?\n\}", text, re.S)
            self.assertIsNotNone(group_match)
            probe = self.root / "verify.conf"
            probe.write_text(
                "$ubu_bg = rgb(080f0d)\n"
                "$ubu_surface = rgb(10201a)\n"
                "$ubu_fg = rgb(d8f5e5)\n"
                "$ubu_muted = rgb(4b7b66)\n"
                "$ubu_accent = rgb(00ff9c)\n"
                "$ubu_accent2 = rgb(00d4ff)\n"
                "$ubu_border_inactive = rgba(1c3b2eaa)\n\n"
                + group_match.group(0)
                + "\n\nwindowrule {\n    name = check-group\n    match:group = true\n    border_size = 2\n}\n"
                + "windowrule {\n    name = check-tiled\n    match:float = false\n    border_size = 2\n}\n"
            )
            r = subprocess.run([hyprland, "--verify-config", "-c", str(probe)], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)


class ObuntuCaptureTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.home = self.root / "home"
        self.cfg = self.home / ".config"
        self.rt = self.root / "runtime"
        self.mockbin = self.root / "mockbin"
        self.logdir = self.root / "logs"
        for d in (self.home, self.cfg, self.rt, self.mockbin, self.logdir):
            d.mkdir(parents=True)
        self.cap_dir = self.home / "Pictures" / "Obuntu-Captures"
        self.ram_dir = self.rt / "obuntu-capture"
        self._install_mocks()

    def tearDown(self):
        self.tmp.cleanup()

    def _write_exec(self, name: str, script: str):
        p = self.mockbin / name
        p.write_text("#!/usr/bin/env bash\n" + script)
        p.chmod(0o755)

    def _install_mocks(self):
        # Mock grim: writes FAKE_PNG to the last argument
        self._write_exec(
            "grim",
            f'out="${{@: -1}}"\n'
            f'python3 -c \'import sys; open(sys.argv[1], "wb").write(bytes.fromhex("{FAKE_PNG.hex()}"))\' "$out"\n',
        )
        # Mock wl-copy: saves argv and stdin bytes
        self._write_exec(
            "wl-copy",
            f'printf "%s\\n" "$*" > "{self.logdir}/wl-copy.args"\n'
            f'cat > "{self.logdir}/wl-copy.data"\n',
        )
        # Mock hyprctl: returns one focused monitor
        self._write_exec(
            "hyprctl",
            'if [[ "${1:-}" == "monitors" ]]; then\n'
            '  echo \'[{"name":"eDP-1","focused":true,"x":0,"y":0,"width":1920,"height":1080,"scale":1.0,"transform":0,"activeWorkspace":{"id":1}}]\'\n'
            'else\n'
            '  echo "{}"\n'
            'fi\n',
        )
        # Mock notify-send: records args, optionally prints scripted action from notify-action file
        self._write_exec(
            "notify-send",
            f'printf "%s\\n" "$@" >> "{self.logdir}/notify.args"\n'
            f'printf -- "---\\n" >> "{self.logdir}/notify.args"\n'
            f'if [[ -f "{self.logdir}/notify.action" ]]; then\n'
            f'  act="$(cat "{self.logdir}/notify.action")"\n'
            f'  rm -f "{self.logdir}/notify.action"\n'
            f'  printf "%s" "$act"\n'
            f'fi\n',
        )
        # Mock obuntu-form: auto-confirm purge
        self._write_exec("obuntu-form", "exit 0\n")
        # Mock satty: writes EDITED_PNG to output filename
        self._write_exec(
            "satty",
            f'out=""\n'
            f'while (( $# )); do\n'
            f'  if [[ "$1" == "--output-filename" ]]; then out="$2"; shift 2; else shift; fi\n'
            f'done\n'
            f'printf "%s\\n" "$out" > "{self.logdir}/satty.out"\n'
            f'python3 -c \'import sys; open(sys.argv[1], "wb").write(bytes.fromhex("{EDITED_PNG.hex()}"))\' "$out"\n',
        )

    def _env(self, extra: dict[str, str] | None = None) -> dict[str, str]:
        env = os.environ.copy()
        env["HOME"] = str(self.home)
        env["XDG_CONFIG_HOME"] = str(self.cfg)
        env["XDG_RUNTIME_DIR"] = str(self.rt)
        env["WAYLAND_DISPLAY"] = "wayland-test"
        env["OBUNTU_COMMON_SH"] = str(COMMON_SH)
        env["PATH"] = f"{self.mockbin}:{env.get('PATH', '')}"
        if extra:
            env.update(extra)
        return env

    def _run(self, *args: str, extra_env: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [str(CAPTURE_BIN), *args],
            env=self._env(extra_env),
            capture_output=True,
            text=True,
            check=False,
        )

    def test_default_monitor_capture_is_ram_only_and_cleans_up(self):
        r = self._run("monitor")
        self.assertEqual(r.returncode, 0, r.stderr)

        # PNG copied to clipboard
        self.assertEqual((self.logdir / "wl-copy.data").read_bytes(), FAKE_PNG)
        self.assertIn("--type image/png", (self.logdir / "wl-copy.args").read_text())

        # ZERO files written to disk; Pictures/Obuntu-Captures not even created!
        self.assertFalse(self.cap_dir.exists())

        # RAM dir is private 0700 and temporary PNG is auto-cleaned after notification wait finishes
        self.assertTrue(self.ram_dir.is_dir())
        self.assertEqual(stat.S_IMODE(self.ram_dir.stat().st_mode), 0o700)
        self.assertTrue(
            _wait_for(lambda: list(self.ram_dir.glob("*.png")) == []),
            f"RAM temp file lingered: {list(self.ram_dir.iterdir())}",
        )

        # Notification shows RAM-only copy message with Save + Edit (no Show in folder)
        self.assertTrue(_wait_for(lambda: (self.logdir / "notify.args").exists()))
        nargs = (self.logdir / "notify.args").read_text()
        self.assertIn("Monitor Copied", nargs)
        self.assertIn("Copied to clipboard (not saved to disk)", nargs)
        self.assertIn("save=Save to Pictures", nargs)
        self.assertIn("edit=Edit", nargs)
        self.assertNotIn("Show in folder", nargs)

    def test_notification_save_action_persists_file_and_cleans_ram(self):
        (self.logdir / "notify.action").write_text("save")
        r = self._run("monitor")
        self.assertEqual(r.returncode, 0, r.stderr)

        self.assertTrue(
            _wait_for(lambda: self.cap_dir.exists() and len(list(self.cap_dir.glob("monitor-*.png"))) == 1),
            "expected notification Save action to copy PNG to Pictures/Obuntu-Captures",
        )
        saved = list(self.cap_dir.glob("monitor-*.png"))[0]
        self.assertEqual(saved.read_bytes(), FAKE_PNG)
        self.assertTrue(_wait_for(lambda: list(self.ram_dir.glob("*.png")) == []))

    def test_monitor_save_flag_saves_to_pictures_and_copies(self):
        r = self._run("monitor", "--save")
        self.assertEqual(r.returncode, 0, r.stderr)

        self.assertEqual((self.logdir / "wl-copy.data").read_bytes(), FAKE_PNG)
        saved = list(self.cap_dir.glob("monitor-*.png"))
        self.assertEqual(len(saved), 1)
        self.assertEqual(saved[0].read_bytes(), FAKE_PNG)

    def test_save_mode_cli_persists_and_controls_capture(self):
        conf = self.cfg / "obuntu" / "capture.conf"
        conf.parent.mkdir(parents=True, exist_ok=True)
        conf.write_text("FREEZE=0\n")

        self.assertEqual(self._run("save-mode").stdout.strip(), "clipboard")
        self.assertEqual(self._run("save-mode", "status").stdout.strip(), "clipboard")

        self.assertEqual(self._run("save-mode", "save").stdout.strip(), "save")
        self.assertEqual(self._run("save-mode", "status").stdout.strip(), "save")
        text = conf.read_text()
        self.assertIn("FREEZE=0", text)
        self.assertIn("SAVE_FILES=1", text)

        # With SAVE_FILES=1 in capture.conf, plain `monitor` saves to disk
        self.assertEqual(self._run("monitor").returncode, 0)
        self.assertEqual(len(list(self.cap_dir.glob("monitor-*.png"))), 1)

        # Switch back to clipboard-only
        self.assertEqual(self._run("save-mode", "clipboard").stdout.strip(), "clipboard")
        self.assertEqual(self._run("save-mode", "status").stdout.strip(), "clipboard")
        self.assertIn("SAVE_FILES=0", conf.read_text())
        self.assertIn("FREEZE=0", conf.read_text())

    def test_edit_prefers_ram_capture_and_cleans_up_after_editing(self):
        self.ram_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
        ram_png = self.ram_dir / "shot-20261218-120000.png"
        ram_png.write_bytes(FAKE_PNG)

        r = self._run("edit")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertTrue(_wait_for(lambda: not ram_png.exists()), "RAM capture should be removed after editing")
        self.assertTrue(_wait_for(lambda: (self.logdir / "wl-copy.data").exists()))
        self.assertEqual((self.logdir / "wl-copy.data").read_bytes(), EDITED_PNG)

    def test_purge_cleans_ram_and_legacy_disk_captures(self):
        # First purge when Pictures/Obuntu-Captures does not exist: cleans RAM without creating Pictures dir
        self.ram_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
        (self.ram_dir / "shot-1.png").write_bytes(FAKE_PNG)
        r = self._run("purge")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(list(self.ram_dir.iterdir()), [])
        self.assertFalse(self.cap_dir.exists())

        # Purge when both RAM and legacy disk files exist: clears both
        (self.ram_dir / "shot-2.png").write_bytes(FAKE_PNG)
        self.cap_dir.mkdir(parents=True, exist_ok=True)
        (self.cap_dir / "legacy.png").write_bytes(FAKE_PNG)
        r = self._run("purge")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(list(self.ram_dir.iterdir()), [])
        self.assertEqual(list(self.cap_dir.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
