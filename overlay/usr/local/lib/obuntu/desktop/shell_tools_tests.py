"""Tests for the small desktop-shell helper commands in /usr/local/bin (notification
history, ...). They load the scripts as modules and replace the calls that would talk
to mako or Hyprland, so nothing here needs a session.

    python3 -m unittest desktop.shell_tools_tests     (from /usr/local/lib/obuntu)
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import importlib.machinery
import importlib.util
import re
import json
import os
import subprocess
import tempfile
import unittest
import unittest.mock
from pathlib import Path

BIN = Path(__file__).resolve().parents[2].parent / "bin"   # .../usr/local/bin
QS = Path(__file__).resolve().parents[4] / "share/obuntu/quickshell"   # .../usr/share/obuntu/quickshell


def load(script: str):
    loader = importlib.machinery.SourceFileLoader(script.replace("-", "_"), str(BIN / script))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


def note(i: int, summary: str) -> dict:
    return {"id": i, "app": "Demo", "icon": "", "summary": summary, "body": "", "urgency": 1, "desktop_entry": ""}


class ThemeFromGit(unittest.TestCase):
    """Themes people share keep the terminal's colours in a flat colors.toml (no [colors] table)."""
    FLAT = ('accent = "#6E6A58"\nforeground = "#ebdbb2"\nbackground = "#0D0D0D"\n'
            + "".join(f'color{i} = "#{i:02x}{i:02x}{i + 16:02x}"\n' for i in range(16)))

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.ts = load("obuntu-theme-set")
        self.ts.USER_THEMES_DIR = Path(self.tmp.name) / "themes"

    def tearDown(self):
        self.tmp.cleanup()

    def install(self, colors: str, images: tuple[str, ...] = ()) -> Path:
        def clone(cmd, **_kw):
            repo = Path(cmd[-1])
            (repo / "backgrounds").mkdir(parents=True)
            (repo / "colors.toml").write_text(colors)
            (repo / "hyprland.conf").write_text("exec = evil")
            for n in images:
                (repo / "backgrounds" / n).write_bytes(n.encode())
            return subprocess.CompletedProcess(cmd, 0, "", "")
        with unittest.mock.patch.object(self.ts.subprocess, "run", side_effect=clone):
            return self.ts.USER_THEMES_DIR / self.ts.install_theme("https://github.com/a/omarchy-black-gold-theme")

    def test_flat_terminal_colours_become_a_theme(self):
        d = self.install(self.FLAT, ("b.png", "a.png"))
        self.assertEqual(d.name, "black-gold")
        c = self.ts.validate_colors(d / "colors.toml")
        self.assertEqual(sorted(c), sorted(self.ts.REQUIRED_COLORS))
        self.assertEqual((c["bg"], c["fg"], c["accent"], c["red"], c["cyan"], c["muted"]),
                         ("#0d0d0d", "#ebdbb2", "#6e6a58", "#010111", "#060616", "#080818"))
        self.assertIn('appearance = "dark"', (d / "theme.toml").read_text())
        self.assertEqual((d / "wallpaper.png").read_bytes(), b"a.png")      # the first background
        self.assertFalse((d / "hyprland.conf").exists())

    def test_a_file_without_enough_colours_is_refused(self):
        with self.assertRaises(self.ts.ThemeError):
            self.install('background = "#000000"\nforeground = "#ffffff"\n')
        with self.assertRaises(self.ts.ThemeError):
            self.install(self.FLAT.replace('color1 = "#010111"', 'color1 = "rgb(1,1,1)"'))


class NotifyHistory(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        os.environ["XDG_RUNTIME_DIR"] = self.tmp.name
        self.nc = load("obuntu-notify-ctl")
        self.nc.CLEARED = Path(self.tmp.name) / "obuntu" / "notify-cleared"
        self.live = [note(3, "On screen now")]
        self.old = [note(2, "Closed one"), note(1, "Older one")]
        self.nc.mako_call = lambda m: {"ListNotifications": self.live, "ListHistory": self.old}[m]

    def tearDown(self):
        self.tmp.cleanup()

    def test_on_screen_notifications_are_listed(self):
        # The history panel said "Nothing new" while pop-ups were still showing
        items = self.nc.history()
        self.assertEqual([n["id"] for n in items], [3, 2, 1])
        self.assertTrue(items[0]["on_screen"])
        self.assertFalse(items[1]["on_screen"])

    def test_ask_ai_picks_the_newest_error_on_screen_and_closes_it(self):
        # mako 1.x passes a right-click binding no notification id: the helper chooses
        self.live[:] = [note(5, "Zyxqa App stopped"), note(4, "Mia"), note(3, "Sync failed")]
        calls, launched = [], []
        self.nc.run = lambda *a, **k: calls.append(a) or subprocess.CompletedProcess(a, 0, "", "")
        with unittest.mock.patch.object(self.nc.subprocess, "Popen", lambda argv, **k: launched.append(argv)):
            self.assertEqual(self.nc.main(["ask-ai"]), 0)
        self.assertEqual(calls, [("makoctl", "dismiss", "-n", "5")])
        self.assertEqual(launched[0][:6], ["obuntu-ai", "explain", "--from", "notification", "--id", "5"])
        self.assertIn("Zyxqa App stopped", launched[0])
        self.assertIn("Demo", launched[0])                       # the app name

    def test_ask_ai_on_an_ordinary_popup_just_closes_it(self):
        self.live[:] = [note(4, "Mia")]
        calls, launched = [], []
        self.nc.run = lambda *a, **k: calls.append(a) or subprocess.CompletedProcess(a, 0, "", "")
        with unittest.mock.patch.object(self.nc.subprocess, "Popen", lambda argv, **k: launched.append(argv)):
            self.assertEqual(self.nc.main(["ask-ai"]), 0)
        self.assertEqual(calls, [("makoctl", "dismiss")])
        self.assertEqual(launched, [])

    def test_clear_hides_on_screen_ones_too(self):
        self.assertEqual(self.nc.main(["clear"]), 0)
        self.assertEqual(self.nc.history(), [])
        self.old.insert(0, note(4, "New after clear"))
        self.assertEqual([n["id"] for n in self.nc.history()], [4])

    def test_no_duplicates(self):
        self.old.insert(0, note(3, "On screen now"))
        self.assertEqual([n["id"] for n in self.nc.history()], [3, 2, 1])


class PerfEndApp(unittest.TestCase):
    def test_desktop_processes_cannot_be_ended(self):
        # The Performance panel offered "End app" on Hyprland (ends the whole session)
        import sys
        sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
        from system import perf_snapshot as ps
        proc = lambda comm, exe="": {"comm": comm, "exe": exe, "argv": [comm]}
        for comm, name in [("Hyprland", "Hyprland"), ("quickshell", "Obuntu shell"), ("systemd", "systemd"),
                           ("xdg-desktop-portal-hyprland", "xdg-desktop-portal-hyprland"),
                           ("pipewire", "pipewire"), ("hyprpolkitagent", "hyprpolkitagent")]:
            self.assertTrue(ps.is_essential(proc(comm), name), comm)
        for comm, name in [("ghostty", "Ghostty"), ("firefox", "Firefox"), ("thunar", "Files")]:
            self.assertFalse(ps.is_essential(proc(comm), name), comm)


class PerfAppNamesSharedLauncher(unittest.TestCase):
    """Several launcher entries running one program with different arguments
    (obuntu-mac-app open <app>) were all named after whichever entry was read first,
    so every Mac app showed as "ChatGPT" in the Performance panel."""

    def test_entries_sharing_a_launcher_are_told_apart_by_arguments(self):
        import sys, os
        sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
        from system import perf_snapshot as ps
        apps = Path(os.path.expanduser("~/.local/share/applications"))
        apps.mkdir(parents=True, exist_ok=True)
        for key, name in [("chatgpt", "ChatGPT (OpenAI Desktop)"), ("spotify", "Spotify"), ("teams", "Microsoft Teams")]:
            (apps / f"obuntu-mac-{key}.desktop").write_text(
                f"[Desktop Entry]\nType=Application\nName={name}\nExec=obuntu-mac-app open {key} %U\n")
        (apps / "solo.desktop").write_text("[Desktop Entry]\nType=Application\nName=Solo App\nExec=solo-bin --flag\n")
        ps._desktop_names = None
        try:
            wrapper = {"comm": "python3", "exe": "/usr/bin/python3.13",
                       "argv": ["python3", "/home/u/.local/bin/obuntu-mac-app", "open", "spotify"]}
            self.assertEqual(ps.app_name(wrapper), "Spotify")
            wrapper["argv"][-1] = "teams"
            self.assertEqual(ps.app_name(wrapper), "Microsoft Teams")
            direct = {"comm": "obuntu-mac-app", "exe": "/usr/local/bin/obuntu-mac-app",
                      "argv": ["obuntu-mac-app", "open", "chatgpt"]}
            self.assertEqual(ps.app_name(direct), "ChatGPT (OpenAI Desktop)")
            # no entry's arguments match: the program's own name, never another app's
            direct["argv"] = ["obuntu-mac-app", "list"]
            self.assertEqual(ps.app_name(direct), "obuntu-mac-app")
            # a program with a single entry keeps that entry's name whatever its arguments
            solo = {"comm": "solo-bin", "exe": "/usr/bin/solo-bin", "argv": ["solo-bin", "--other"]}
            self.assertEqual(ps.app_name(solo), "Solo App")
        finally:
            ps._desktop_names = None


class PerfAppNamesBundlesAndInlineCode(unittest.TestCase):
    def test_mac_app_bundles_and_inline_interpreter_code(self):
        import sys, os, plistlib, tempfile
        sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
        from system import perf_snapshot as ps
        ps._desktop_names = None
        with tempfile.TemporaryDirectory() as d:
            app = Path(d) / "Some Player.app"
            (app / "Contents/Frameworks/Some Player Helper (Renderer).app/Contents/MacOS").mkdir(parents=True)
            with open(app / "Contents/Info.plist", "wb") as f:
                plistlib.dump({"CFBundleName": "SomePlayer", "CFBundleDisplayName": "Some Player"}, f)
            main = {"comm": "obuntu-mac", "exe": "/home/u/.local/bin/obuntu-mac", "argv": ["obuntu-mac", "open", str(app)]}
            self.assertEqual(ps.app_name(main), "Some Player")
            helper = {"comm": "CrRendererMain", "exe": "/home/u/.local/bin/obuntu-mac",
                      "argv": ["obuntu-mac", "run", str(app / "Contents/Frameworks/Some Player Helper (Renderer).app/Contents/MacOS/Some Player Helper (Renderer)"), "--type=renderer"]}
            self.assertEqual(ps.app_name(helper), "Some Player")
            bare = Path(d) / "NoPlist.app"
            bare.mkdir()
            self.assertEqual(ps.app_name({"comm": "x", "exe": "/usr/bin/x", "argv": ["x", "exec", str(bare)]}), "NoPlist")
        code = {"comm": "python3", "exe": "/usr/bin/python3.13", "argv": ["python3", "-c", "for x in f: print(os.path.join(r,x))"]}
        self.assertEqual(ps.app_name(code), "Python")
        ps._desktop_names = None


class ThemeModeSwitch(unittest.TestCase):
    """Dark -> light -> dark must come back to your dark theme, not the light
    theme's family partner (hackerman -> latte -> catppuccin, seen on a real PC)."""

    def setUp(self):
        import sys
        self.tmp = tempfile.TemporaryDirectory()
        self.ts = load("obuntu-theme-set")
        self.ts.THEMES_DIR = BIN.parents[1] / "share/obuntu/themes"
        self.ts.USER_THEMES_DIR = Path(self.tmp.name) / "user-themes"
        self.ts.STATE_DIR = Path(self.tmp.name) / "state"
        self.ts.CUR_FILE = self.ts.STATE_DIR / "current-theme"
        self.applied = []

        def apply(name, reload_apps=True):
            self.applied.append(name)
            self.ts.STATE_DIR.mkdir(parents=True, exist_ok=True)
            self.ts.CUR_FILE.write_text(name + "\n")
        self.ts.apply_theme = apply
        self.argv = sys.argv

    def tearDown(self):
        import sys
        sys.argv = self.argv
        self.tmp.cleanup()

    def mode(self, m):
        import sys
        sys.argv = ["obuntu-theme-set", "--mode", m]
        self.ts.main()
        return self.applied[-1]

    def test_round_trip_keeps_your_dark_theme(self):
        self.ts.STATE_DIR.mkdir(parents=True)
        self.ts.CUR_FILE.write_text("hackerman\n")       # chosen before mode memory existed
        self.assertEqual(self.ts.theme_info(self.mode("light"))["appearance"], "light")
        self.assertEqual(self.mode("dark"), "hackerman")

    def test_round_trip_from_latte_keeps_your_light_theme(self):
        self.ts.STATE_DIR.mkdir(parents=True)
        self.ts.CUR_FILE.write_text("catppuccin-latte\n")
        self.mode("dark")
        self.assertEqual(self.mode("light"), "catppuccin-latte")

    def test_family_partner_when_nothing_remembered(self):
        self.ts.STATE_DIR.mkdir(parents=True)
        self.ts.CUR_FILE.write_text("catppuccin\n")
        self.assertEqual(self.mode("light"), "catppuccin-latte")


class GlassThemes(unittest.TestCase):
    """A [glass] table makes surfaces see-through; without one nothing may change."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.home = Path(self.tmp.name)
        self.ts = load("obuntu-theme-set")

    def apply(self, theme, **env):
        e = {"PATH": "/usr/bin:/bin", "HOME": str(self.home), "OBUNTU_TESTING": "1", "PYTHONDONTWRITEBYTECODE": "1",
             "OBUNTU_POWER_PROFILE": "balanced",
             "OBUNTU_THEMES_DIR": str(BIN.parents[1] / "share/obuntu/themes"), **env}
        subprocess.run([_sys.executable, str(BIN / "obuntu-theme-set"), theme, "--no-reload"], env=e, check=True, capture_output=True)
        cfg = self.home / ".config/obuntu"
        return json.loads((cfg / "current/shell.json").read_text()), (cfg / "corners.conf").read_text(), cfg / "current"

    def test_plain_themes_have_no_glass(self):
        self.apply("liquid-glass")                        # leftovers of a glass theme must go too
        shell, corners, cur = self.apply("tokyo-night")
        self.assertNotIn("glass", shell)
        self.assertNotIn("blur", corners)
        self.assertNotIn("alpha=", (cur / "foot-colors.ini").read_text())
        self.assertNotIn("background-opacity", (cur / "ghostty.conf").read_text())
        self.assertNotIn("background {", (cur / "hyprlock-colors.conf").read_text())
        self.assertNotIn("[urgency", (cur / "mako-colors").read_text())
        self.assertFalse((cur / "lock.jpg").exists())

    def test_glass_reaches_every_part(self):
        for theme in ("liquid-glass", "liquid-glass-light"):
            shell, corners, cur = self.apply(theme)
            self.assertEqual(set(shell["glass"]), set(self.ts.GLASS_KEYS))
            for part in ("blur {", "shadow {", "layerrule {", "ignore_alpha", "col.active_border"):
                self.assertIn(part, corners)
            self.assertEqual(corners.count("{"), corners.count("}"))
            self.assertRegex((cur / "foot-colors.ini").read_text(), r"(?m)^alpha=0\.\d+$")
            self.assertIn("background-opacity", (cur / "ghostty.conf").read_text())
            self.assertIn("border-radius=18", (cur / "mako-colors").read_text())
            self.assertIn("lock.jpg", (cur / "hyprlock-colors.conf").read_text())

    def test_solid_in_power_saver_and_with_reduced_transparency(self):
        shell, corners, _ = self.apply("liquid-glass", OBUNTU_POWER_PROFILE="power-saver")
        self.assertNotIn("glass", shell)
        self.assertNotIn("blur", corners)
        self.assertIn("glass", self.apply("--apply-glass")[0])           # the shell's call when Power saver ends
        shown = self.home / ".config/obuntu/current/shell.json"
        before = shown.stat().st_mtime_ns
        self.apply("--apply-glass")
        self.assertEqual(shown.stat().st_mtime_ns, before)               # already right: nothing rewritten
        self.assertNotIn("glass", self.apply("--apply-glass", OBUNTU_POWER_PROFILE="power-saver")[0])
        self.apply("tokyo-night")
        before = shown.stat().st_mtime_ns
        self.apply("--apply-glass", OBUNTU_POWER_PROFILE="power-saver")
        self.assertEqual(shown.stat().st_mtime_ns, before)
        (self.home / ".config/obuntu/appearance.json").write_text('{"reduce_transparency": true}')
        self.assertNotIn("glass", self.apply("liquid-glass")[0])

    def test_values_are_kept_in_range(self):
        clean = self.ts.clean_glass({"panel_opacity": 0.0, "blur_passes": 99, "radius": "x", "edge": True, "exec": "evil"})
        self.assertEqual(clean["panel_opacity"], 0.5)
        self.assertEqual(clean["blur_passes"], 4)
        self.assertEqual(clean["radius"], 22)
        self.assertEqual(clean["edge"], 0.55)
        self.assertNotIn("exec", clean)
        self.assertIsNone(self.ts.clean_glass(None))
        self.assertIsNone(self.ts.clean_glass("yes"))

    def test_every_glass_layer_is_a_real_surface(self):
        used = set(re.findall(r'WlrLayershell\.namespace: "([\w-]+)"', "".join(p.read_text() for p in QS.rglob("*.qml"))))
        for ns in used - {"obuntu-panel-backdrop", "obuntu-computer-hud", "obuntu-screensaver", "obuntu-dock-keys",
                          "obuntu-snap-preview", "obuntu-voice-corner", "obuntu-capture-picker", "obuntu-dock", "obuntu-hotcorner-"}:
            self.assertRegex(ns, f"^({self.ts.GLASS_LAYERS})$")


class ShowDesktop(unittest.TestCase):
    """Super+D switches to an empty workspace and back: the windows never move, so
    the tiling can't change (moving them out and back re-tiled them side by side)."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        os.environ["XDG_RUNTIME_DIR"] = self.tmp.name
        self.w = load("obuntu-window")
        self.ws = {"id": 1, "name": "1"}
        self.clients = [{"address": "0xa", "workspace": {"id": 1, "name": "1"}, "mapped": True},
                        {"address": "0xb", "workspace": {"id": 1, "name": "1"}, "mapped": True}]
        self.calls = []

        def hj(what):
            if what == "monitors":
                return [{"name": "eDP-1", "focused": True, "activeWorkspace": self.ws, "specialWorkspace": {}}]
            return self.clients if what == "clients" else None

        def disp(*a):
            self.calls.append(a)
            if a[0] == "workspace":
                self.ws = {"id": -1337, "name": a[1][5:]} if a[1].startswith("name:") else {"id": int(a[1]), "name": a[1]}
        self.w.hj, self.w.disp = hj, disp

    def tearDown(self):
        self.tmp.cleanup()

    def test_round_trip_moves_no_window(self):
        self.w.show_desktop()
        self.assertEqual(self.ws["name"], "obuntu-desktop-eDP-1")
        self.w.show_desktop()
        self.assertEqual(self.ws["id"], 1)
        self.assertFalse([c for c in self.calls if c[0] == "movetoworkspacesilent"])

    def test_window_opened_on_the_desktop_comes_back_too(self):
        self.w.show_desktop()
        self.clients.append({"address": "0xc", "workspace": {"id": -1337, "name": "obuntu-desktop-eDP-1"}, "mapped": True})
        self.w.show_desktop()
        self.assertIn(("movetoworkspacesilent", "1,address:0xc"), self.calls)
        self.assertEqual(self.ws["id"], 1)

    def test_empty_workspace_stays(self):
        self.clients = []
        self.w.show_desktop()
        self.assertEqual(self.ws["id"], 1)


class NetInfo(unittest.TestCase):
    """obuntu-netinfo: the Network panel's stats and DNS provider (made-up addresses)."""

    def setUp(self):
        import subprocess
        self.ni = load("obuntu-netinfo")
        self.calls = []
        self.kind = "ethernet"
        self.dns = ("", "no", "")
        self.failmsg = ""

        def run(*argv, timeout=8):
            self.calls.append(list(argv))
            out, rc = "", 0
            if argv[:2] == ("ip", "-j"):
                out = '[{"dst":"default","gateway":"192.0.2.1","dev":"enp9","metric":100}]'
            elif argv[:3] == ("nmcli", "-t", "-f") and argv[-2:] == ("show", "enp9"):
                out = (f"GENERAL.TYPE:{self.kind}\nGENERAL.CONNECTION:Demo net\nIP4.ADDRESS[1]:192.0.2.10/24\n"
                       "IP4.GATEWAY:192.0.2.1\nCAPABILITIES.SPEED:1000 Mb/s")
            elif "wifi" in argv and "list" in argv:
                out = "no:65 Mbit/s\nyes:270 Mbit/s"
            elif argv[-2:] == ("show", "--active"):
                out = "11111111-2222-3333-4444-555555555555:enp9"
            elif argv[:3] == ("nmcli", "-t", "-f") and argv[3].startswith("ipv4.dns"):
                out = f"ipv4.dns:{self.dns[0]}\nipv4.ignore-auto-dns:{self.dns[1]}\nipv6.dns:{self.dns[2]}"
            elif argv[1:3] == ("connection", "modify") and self.failmsg:
                return subprocess.CompletedProcess(argv, 1, "", self.failmsg)
            return subprocess.CompletedProcess(argv, rc, out, "")
        self.ni.run = run

    def test_ethernet(self):
        a = self.ni.active()
        self.assertEqual((a["label"], a["speed"], a["ip"], a["gateway"], a["dns"]["mode"]),
                         ("Ethernet", "1 Gbit", "192.0.2.10", "192.0.2.1", "auto"))
        self.assertEqual(a["uuid"], "11111111-2222-3333-4444-555555555555")

    def test_wifi_rate_and_preset_dns(self):
        self.kind, self.dns = "wifi", ("1.1.1.1,1.0.0.1", "yes", "2606:4700:4700::1111")
        a = self.ni.active()
        self.assertEqual((a["label"], a["speed"], a["dns"]["mode"]), ("Wi-Fi", "270 Mbit", "cloudflare"))

    def test_custom_dns_detected(self):
        self.dns = ("192.0.2.53", "yes", "")
        self.assertEqual(self.ni.active()["dns"]["mode"], "custom")

    def mod(self):
        return next(c for c in self.calls if c[1:3] == ["connection", "modify"])

    def test_set_preset_covers_ipv6(self):
        self.assertTrue(self.ni.set_dns("11111111-2222-3333-4444-555555555555", "quad9", [])["ok"])
        m = self.mod()
        self.assertEqual(m[m.index("ipv4.dns") + 1], "9.9.9.9 149.112.112.112")
        self.assertEqual(m[m.index("ipv6.dns") + 1], "2620:fe::fe 2620:fe::9")
        self.assertEqual(m[m.index("ipv4.ignore-auto-dns") + 1], "yes")
        self.assertIn(["nmcli", "device", "reapply", "enp9"], self.calls)
        self.assertFalse([c for c in self.calls if c[0] in ("pkexec", "sudo")])

    def test_auto_clears(self):
        self.ni.set_dns("u", "auto", [])
        m = self.mod()
        self.assertEqual((m[m.index("ipv4.dns") + 1], m[m.index("ipv4.ignore-auto-dns") + 1],
                          m[m.index("ipv6.ignore-auto-dns") + 1]), ("", "no", "no"))

    def test_custom_validated_and_split(self):
        self.assertFalse(self.ni.set_dns("u", "custom", ["not-an-ip"])["ok"])
        self.assertFalse(self.ni.set_dns("u", "custom", [])["ok"])
        self.calls.clear()
        self.assertTrue(self.ni.set_dns("u", "custom", ["192.0.2.53", "2001:db8::53"])["ok"])
        m = self.mod()
        self.assertEqual((m[m.index("ipv4.dns") + 1], m[m.index("ipv6.dns") + 1]), ("192.0.2.53", "2001:db8::53"))

    def test_ping_needs_no_ping_program(self):
        # Obuntu has no ping binary: an unprivileged ICMP socket, loopback only here
        import socket
        try:
            socket.socket(socket.AF_INET, socket.SOCK_DGRAM, socket.IPPROTO_ICMP).close()
        except OSError:
            self.skipTest("ping sockets not allowed here (net.ipv4.ping_group_range)")
        self.assertTrue(self.ni.ping("127.0.0.1")["ok"])
        self.assertFalse(self.ni.ping("not-an-ip")["ok"])

    def test_cancelled_password_is_plain_words(self):
        self.failmsg = "Error: Failed to modify connection: Insufficient privileges / not authorized"
        r = self.ni.set_dns("u", "google", [])
        self.assertFalse(r["ok"])
        self.assertIn("password prompt was cancelled", r["error"])


class PopupRules(unittest.TestCase):
    """Static checks on the Quickshell panels (found by clicking around in the test VM)."""

    def qml_files(self):
        files = sorted(QS.rglob("*.qml"))
        self.assertTrue(files, f"no QML under {QS}")
        return files

    def test_click_away_popups_never_take_exclusive_keyboard(self):
        # An Exclusive layer gets every pointer event in Hyprland, so the outside
        # click that should close the popup never reached the catcher
        bad = [f.name for f in self.qml_files()
               if "PopupDismiss" in f.read_text() and "dismiss.held ? WlrKeyboardFocus.Exclusive" in f.read_text()]
        self.assertEqual(bad, [])

    def test_popup_menus_use_their_own_grab(self):
        # A Hyprland focus grab keeps the pointer out of xdg popups (PopupWindow), so
        # the dock's right-click menu items could not be clicked: menus in popups hold
        # the popup grab (grabFocus) and their PopupDismiss sets grab: false
        import re
        bad = []
        for f in self.qml_files():
            t = f.read_text()
            popups = set(re.findall(r"PopupWindow \{\s*id: (\w+)", t))
            for block in re.findall(r"PopupDismiss \{(.*?)\n    \}", t, re.S):
                m = re.search(r"windows: \[([^\]]*)\]", block)
                ids = {x.strip() for x in m.group(1).split(",")} if m else set()
                if ids & popups and "grab: false" not in block:
                    bad.append(f.name)
        self.assertEqual(bad, [])

class AppSourceAndUninstall(unittest.TestCase):
    """obuntu-app: which installer an app came from, and what may be removed."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name)
        self.home = self.root / "home"
        self.home.mkdir()
        self.app = load("obuntu-app")
        self.app.HOME = self.home
        self.app.DATA_HOME = self.home / ".local/share"
        (self.app.DATA_HOME / "applications").mkdir(parents=True)
        os.environ["XDG_DATA_DIRS"] = str(self.root / "share")
        self.sysapps = self.root / "share/applications"
        self.sysapps.mkdir(parents=True)
        self.calls = []
        self.pkgs = {}      # file -> package for dpkg -S
        self.app.run = self.fake_run

    def tearDown(self):
        self.tmp.cleanup()

    def fake_run(self, argv, timeout=8):
        self.calls.append(argv)
        if argv[0] == "dpkg":
            pkg = self.pkgs.get(argv[2])
            return (0, f"{pkg}: {argv[2]}\n") if pkg else (1, "")
        if argv[0] == "dpkg-query":
            return 0, "1.2.3\t2048"
        if argv[:3] == ["env", "LC_ALL=C", "apt-get"]:
            return 0, "".join(f"Remv {p} [1]\n" for p in self.plan.get(argv[-1], [argv[-1]]))
        return 0, ""

    plan = {}

    def desktop(self, name, body="", where=None):
        d = where or self.sysapps
        f = d / f"{name}.desktop"
        f.write_text(f"[Desktop Entry]\nType=Application\nName={name.title()}\nExec=true\n{body}")
        self.pkgs[str(f)] = name
        return f

    def test_apt_app_maps_to_its_package_with_version_and_size(self):
        self.desktop("zathura")
        i = self.app.info("zathura")
        self.assertEqual((i["source"], i["package"], i["version"], i["size"]), ("apt", "zathura", "1.2.3", 2048 * 1024))
        self.assertTrue(i["removable"])
        self.assertTrue(i["needs_root"])
        self.assertIn("apt package zathura", i["what"])

    def test_a_terminal_app_you_added_can_be_removed(self):
        """obuntu-tui's launchers start with obuntu-, and were refused as "part of Obuntu itself"."""
        apps = self.app.DATA_HOME / "applications"
        self.desktop("obuntu-tui-disk", "X-Obuntu-TUI=true\n", where=apps)
        i = self.app.info("obuntu-tui-disk")
        self.assertEqual((i["source"], i["package"], i["removable"], i["needs_root"]), ("tui", "disk", True, False))
        self.assertEqual(self.app.uninstall_cmd({"source": "tui", "package": "disk"}, apps)[0], ["obuntu-tui", "remove", "disk"])
        self.desktop("obuntu-tui-fake", where=self.sysapps)
        self.assertFalse(self.app.info("obuntu-tui-fake")["removable"])

    def test_other_sources_map_to_their_installer(self):
        snaps = self.root / "snapd"
        snaps.mkdir()
        self.app.SNAP_DIR = snaps
        self.desktop("firefox_firefox", "X-SnapInstanceName=firefox\n", snaps)
        self.assertEqual(self.app.info("firefox_firefox")["source"], "snap")
        self.assertEqual(self.app.info("firefox_firefox")["package"], "firefox")
        fp = self.home / ".local/share/flatpak/exports/share/applications"
        fp.mkdir(parents=True)
        self.desktop("org.gimp.GIMP", "X-Flatpak=org.gimp.GIMP\n", fp)
        i = self.app.info(str(fp / "org.gimp.GIMP.desktop"))
        self.assertEqual((i["source"], i["package"], i["scope"]), ("flatpak", "org.gimp.GIMP", "user"))
        self.desktop("obuntu-appimage-foo", "X-Obuntu-AppImage=/nonexistent\n", self.app.DATA_HOME / "applications")
        self.assertEqual(self.app.info("obuntu-appimage-foo")["source"], "appimage")
        self.assertFalse(self.app.info("obuntu-appimage-foo")["needs_root"])
        self.desktop("obuntu-webapp-bar", where=self.app.DATA_HOME / "applications")
        self.assertEqual(self.app.info("obuntu-webapp-bar")["source"], "webapp")
        self.desktop("mytool", where=self.app.DATA_HOME / "applications")
        self.assertEqual(self.app.info("mytool")["source"], "user")

    def test_core_apps_are_refused_with_a_plain_reason(self):
        for ident, word in (("thunar", "file manager"), ("foot", "terminal"), ("obuntu-welcome", "part of Obuntu"),
                            ("dev.obuntu.ai", "part of Obuntu")):
            self.desktop(ident)
            i = self.app.info(ident)
            self.assertFalse(i["removable"], ident)
            self.assertIn(word, i["reason"], ident)
        # a core package behind an ordinary desktop id, and a system settings app
        f = self.desktop("somefm")
        self.pkgs[str(f)] = "thunar"
        self.assertIn("core package", self.app.info("somefm")["reason"])
        self.desktop("settingsy", "Categories=Settings;System;\n")
        self.assertIn("settings", self.app.info("settingsy")["reason"])

    def test_refused_app_is_never_uninstalled(self):
        self.desktop("thunar")
        self.assertEqual(self.app.uninstall("thunar"), 1)
        self.assertFalse([c for c in self.calls if c[0] == "pkexec"])

    def test_plan_blocks_a_removal_that_would_take_a_core_package(self):
        self.desktop("someplugin")
        self.plan = {"someplugin": ["someplugin", "obuntu-core"]}
        i = self.app.info("someplugin", plan=True)
        self.assertFalse(i["removable"])
        self.assertIn("obuntu-core", i["reason"])
        self.plan = {"someplugin": ["someplugin", "libfoo"]}
        i = self.app.info("someplugin", plan=True)
        self.assertTrue(i["removable"])
        self.assertEqual(i["also"], ["libfoo"])

    def test_uninstall_runs_pkexec_only_for_root_sources_and_unpins(self):
        self.desktop("zathura")
        called = []
        self.app.subprocess = type("S", (), {"call": staticmethod(lambda argv: called.append(argv) or 0)})
        self.assertEqual(self.app.uninstall("zathura"), 0)
        self.assertEqual(called[0][:2], ["pkexec", "env"])
        self.assertEqual(called[0][-3:], ["remove", "-y", "zathura"])
        self.assertNotIn("purge", called[0])
        self.assertIn(["obuntu-dock", "unpin", "zathura.desktop"], self.calls)
        called.clear()
        f = self.desktop("mytool", where=self.app.DATA_HOME / "applications")
        self.assertEqual(self.app.uninstall("mytool"), 0)
        self.assertFalse(called)           # a plain launcher entry needs no root and no command
        self.assertFalse(f.exists())

    def test_dry_run_changes_nothing(self):
        f = self.desktop("mytool", where=self.app.DATA_HOME / "applications")
        self.assertEqual(self.app.uninstall("mytool", dry=True), 0)
        self.assertTrue(f.exists())

    def test_unknown_app(self):
        self.assertFalse(self.app.info("nope")["found"])
        self.assertEqual(self.app.uninstall("nope"), 1)


class RemoveOneNotification(unittest.TestCase):
    """Swiping one notification away in the list: it stays away, the others stay, and Undo brings it back."""

    def setUp(self):
        import importlib.machinery
        import importlib.util
        import pathlib
        import tempfile
        src = pathlib.Path(__file__).resolve().parents[3] / "bin" / "obuntu-notify-ctl"
        loader = importlib.machinery.SourceFileLoader("notify_ctl_under_test", str(src))
        self.m = importlib.util.module_from_spec(importlib.util.spec_from_loader(loader.name, loader))
        loader.exec_module(self.m)
        d = tempfile.TemporaryDirectory()
        self.addCleanup(d.cleanup)
        self.m.RUNTIME = pathlib.Path(d.name)
        self.m.CLEARED, self.m.REMOVED = self.m.RUNTIME / "c", self.m.RUNTIME / "r"
        self.ran = []
        self.m.run = lambda *a, **k: self.ran.append(a)
        rows = [{"id": i, "app": "a", "icon": "", "summary": str(i), "body": "", "urgency": 1, "desktop_entry": ""} for i in (5, 6, 7)]
        self.m.mako_call = lambda method: rows if method == "ListHistory" else []

    def ids(self):
        return [n["id"] for n in self.m.history()]

    def test_remove_and_undo(self):
        self.assertEqual(self.m.main(["remove", "6"]), 0)
        self.assertEqual(self.ids(), [7, 5])
        self.assertIn(("makoctl", "dismiss", "-n", "6"), self.ran, "also off the screen")
        self.m.main(["remove", "7"])
        self.assertEqual(self.ids(), [5])
        self.m.main(["unremove", "6"])
        self.assertEqual(self.ids(), [6, 5])

    def test_only_a_number_is_accepted(self):
        self.assertEqual(self.m.main(["remove", "-a"]), 2)
        self.assertEqual((self.ids(), self.ran), ([7, 6, 5], []))


class ThemeKeepsWallpaper(unittest.TestCase):
    """Themes are colour/surface schemas: switching themes keeps the active desktop background
    while Appearance > Wallpaper (obuntu-wallpaper) chooses desktop images."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        root = Path(self.tmp.name)
        self.ts = load("obuntu-theme-set")
        self.ts.THEMES_DIR = Path(__file__).resolve().parents[4] / "share/obuntu/themes"
        self.ts.USER_THEMES_DIR = root / "user-themes"
        self.ts.CURRENT_DIR = root / "current"
        self.ts.STATE_DIR = root / "state"
        self.ts.CUR_FILE = self.ts.STATE_DIR / "current-theme"
        self.ts.PREV_FILE = self.ts.STATE_DIR / "previous-theme"
        self.ts.LOCK_PICTURE = self.ts.CURRENT_DIR / "lock.jpg"
        self.ts.GREETER_DIR = root / "no-greeter"
        self.ts.ap.OB_CFG = root / "obuntu"
        self.ts.ap.PREFS = self.ts.ap.OB_CFG / "appearance.json"
        self.ts.ap.CORNERS_CONF = self.ts.ap.OB_CFG / "corners.conf"
        self.ts.ap.CURRENT_DIR = self.ts.CURRENT_DIR
        self.ts.ap.STATE_DIR = self.ts.STATE_DIR

    def hp_path(self) -> str:
        for line in (self.ts.CURRENT_DIR / "hyprpaper.conf").read_text().splitlines():
            if line.strip().startswith("path ="):
                return line.split("=", 1)[1].strip()
        return ""

    def test_switching_themes_keeps_previous_background(self):
        # First theme apply uses obuntu-obsidian's artwork
        self.ts.apply_theme("obuntu-obsidian", reload_apps=False)
        self.assertIn("wallpaper", self.hp_path())
        # Switching to liquid-glass keeps obuntu-obsidian's background image instead of replacing it
        self.ts.apply_theme("liquid-glass", reload_apps=False)
        self.assertEqual(self.hp_path(), str(self.ts.THEMES_DIR / "obuntu-obsidian/wallpaper.jpg"))
        # Switching to liquid-glass-light keeps the same background image too
        self.ts.apply_theme("liquid-glass-light", reload_apps=False)
        self.assertEqual(self.hp_path(), str(self.ts.THEMES_DIR / "obuntu-obsidian/wallpaper.jpg"))

    def test_explicit_reset_switches_to_active_themes_artwork(self):
        self.ts.apply_theme("obuntu-obsidian", reload_apps=False)
        self.ts.apply_theme("liquid-glass", reload_apps=False)
        self.ts.ap.save_prefs(wallpaper=None)
        self.ts.apply_wallpaper()
        self.assertTrue(self.hp_path().endswith("/current/wallpaper.jpg"))


if __name__ == "__main__":
    unittest.main()
