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
import os
import tempfile
import unittest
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


if __name__ == "__main__":
    unittest.main()
