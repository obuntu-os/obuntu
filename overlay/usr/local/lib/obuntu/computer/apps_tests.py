"""Offline tests for the apps-first inventory (computer.apps). Fake .desktop dirs only."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import atexit
import json
import os
import pathlib
import shutil
import sys
import tempfile
import unittest

_TMP = tempfile.mkdtemp(prefix="obuntu-apps-tests-")
atexit.register(shutil.rmtree, _TMP, True)
os.environ.update(HOME=_TMP, XDG_CONFIG_HOME=f"{_TMP}/config", XDG_DATA_HOME=f"{_TMP}/data", XDG_DATA_DIRS=f"{_TMP}/sys")
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

from computer import apps as A  # noqa: E402

USER = pathlib.Path(_TMP, "data/applications")
SYS = pathlib.Path(_TMP, "sys/applications")


def desk(d: pathlib.Path, fid: str, name: str, cats: str = "", exec_: str = "x", nodisplay: bool = False):
    d.mkdir(parents=True, exist_ok=True)
    (d / fid).write_text("[Desktop Entry]\nType=Application\n" f"Name={name}\nExec={exec_}\nCategories={cats}\n"
                         + ("NoDisplay=true\n" if nodisplay else ""))


def webapp(slug: str, name: str, url: str):
    desk(USER, f"obuntu-webapp-{slug}.desktop", name, "Network;", f"brave-browser --app={url} --class=x")


class AppsFirst(unittest.TestCase):
    def setUp(self):
        shutil.rmtree(USER, ignore_errors=True)
        shutil.rmtree(SYS, ignore_errors=True)
        A._CACHE["apps"] = None

    def apps(self):
        return A.scan_apps(use_cache=False)

    def test_installed_app_beats_web_app_and_site(self):
        desk(SYS, "thunderbird.desktop", "Thunderbird", "Network;Email;")
        webapp("outlook", "Outlook", "https://outlook.office.com")
        ch = A.resolve("email", self.apps())
        self.assertEqual((ch.kind, ch.argv), ("app", ["gtk-launch", "thunderbird"]))
        self.assertEqual(A.resolve("check my mail", self.apps()).label, "Thunderbird")

    def test_ghostty_is_started_directly_not_through_its_desktop_entry(self):
        # Ghostty 1.3's desktop entry is DBusActivatable: gtk-launch never opens a window
        desk(SYS, "com.mitchellh.ghostty.desktop", "Ghostty", "System;TerminalEmulator;")
        app = next(a for a in self.apps() if a.id == "com.mitchellh.ghostty.desktop")
        self.assertEqual(A._launch(app), ["obuntu-launch", "terminal"])

    def test_dbus_activatable_entry_runs_its_exec_line_directly(self):
        # Thunar: gtk-launch exits 0 but no window appears (batch 4), so run Exec without field codes
        d = SYS
        d.mkdir(parents=True, exist_ok=True)
        (d / "thunar.desktop").write_text("[Desktop Entry]\nType=Application\nName=Thunar File Manager\n"
                                          "Exec=sh --thunar %U\nDBusActivatable=true\n")
        (d / "plain.desktop").write_text("[Desktop Entry]\nType=Application\nName=Plain\nExec=sh %U\n")
        self.assertEqual(A.resolve("Thunar", self.apps()).argv, ["sh", "--thunar"])
        self.assertEqual(A.resolve("plain", self.apps()).argv, ["gtk-launch", "plain"])

    def test_web_app_when_no_native_app(self):
        webapp("outlook", "Outlook", "https://outlook.office.com")
        webapp("spotify", "Spotify", "https://open.spotify.com")
        self.assertEqual(A.resolve("mail", self.apps()).argv, ["gtk-launch", "obuntu-webapp-outlook"])
        self.assertEqual(A.resolve("play some music", self.apps()).kind, "webapp")
        self.assertEqual(A.resolve("outlook calendar", self.apps()).label, "Outlook")  # calendar -> Outlook web app

    def test_native_spotify_and_chat_apps(self):
        desk(SYS, "com.spotify.Client.desktop", "Spotify", "Audio;")
        desk(SYS, "teams-for-linux.desktop", "Teams for Linux", "Network;")
        webapp("teams", "Microsoft Teams", "https://teams.microsoft.com")
        webapp("slack", "Slack", "https://app.slack.com")
        self.assertEqual(A.resolve("spotify", self.apps()).argv, ["gtk-launch", "com.spotify.Client"])
        self.assertEqual(A.resolve("teams", self.apps()).label, "Teams for Linux")
        self.assertEqual(A.resolve("slack", self.apps()).kind, "webapp")

    def test_website_only_when_nothing_fits(self):
        ch = A.resolve("discord", self.apps())
        self.assertEqual(ch.kind, "url")
        self.assertIn("discord.com", ch.argv[-1])

    def test_hidden_entries_and_xdg_precedence(self):
        desk(USER, "thunderbird.desktop", "Thunderbird", "Email;", nodisplay=True)
        desk(SYS, "thunderbird.desktop", "Thunderbird", "Email;")
        self.assertIsNone(A._find_installed(self.apps(), ("thunderbird",), {"Email"}))

    def test_settings_and_system_commands(self):
        which = shutil.which
        A.shutil.which = lambda c: "/usr/bin/" + c
        try:
            self.assertEqual(A.resolve("wifi", []).argv, ["obuntu-network"])
            self.assertEqual(A.resolve("vpn", []).argv, ["obuntu-vpn"])
            self.assertEqual(A.resolve("files", []).argv, ["obuntu-launch", "files"])
            self.assertEqual(A.resolve("terminal", []).argv, ["obuntu-launch", "terminal"])
            self.assertEqual(A.resolve("settings", []).argv, ["obuntu-menu", "setup"])
            self.assertEqual(A.resolve("wallpaper", []).argv, ["obuntu-wallpaper", "menu"])
        finally:
            A.shutil.which = which

    def test_named_app_lookup(self):
        desk(SYS, "org.gnome.Calculator.desktop", "Calculator", "Utility;")
        self.assertEqual(A.resolve("calculator", self.apps()).argv, ["gtk-launch", "org.gnome.Calculator"])
        self.assertIsNone(A.resolve("frobnicator", self.apps()))

    def test_site_home_page_maps_to_app_but_deep_links_stay_web(self):
        webapp("teams", "Microsoft Teams", "https://teams.microsoft.com")
        desk(SYS, "spotify.desktop", "Spotify", "Audio;")
        apps = self.apps()
        self.assertEqual(A.app_for_url("https://teams.microsoft.com/", apps).kind, "webapp")
        self.assertEqual(A.app_for_url("open.spotify.com", apps).label, "Spotify")
        self.assertIsNone(A.app_for_url("https://open.spotify.com/track/123", apps))
        self.assertIsNone(A.app_for_url("https://example.org/", apps))

    def test_open_url_respects_named_site_and_open_app_resolves(self):
        from computer.actuator import WaylandActuator
        desk(SYS, "spotify.desktop", "Spotify", "Audio;")
        A._CACHE["apps"] = None
        act = WaylandActuator(dry_run=True)
        act.task_goal = "put on some music"
        self.assertIn("gtk-launch spotify", act.open_url("https://open.spotify.com")[1])
        act.task_goal = "open open.spotify.com in the browser"
        self.assertIn("open_url(https://open.spotify.com)", act.open_url("https://open.spotify.com")[1])
        self.assertIn("gtk-launch spotify", act.open_app("music", [])[1])

    def test_inventory_text_for_planners(self):
        desk(SYS, "thunderbird.desktop", "Thunderbird", "Email;")
        webapp("teams", "Microsoft Teams", "https://teams.microsoft.com")
        cfg = pathlib.Path(_TMP, "config/obuntu")
        cfg.mkdir(parents=True, exist_ok=True)
        (cfg / "defaults.json").write_text(json.dumps({"browser": "/usr/share/applications/zen.desktop"}))
        txt = A.inventory_text(self.apps())
        self.assertTrue(txt.startswith("Prefer installed apps"))
        self.assertIn("mail: Thunderbird", txt)
        self.assertIn("teams: Microsoft Teams (web app)", txt)
        self.assertIn("browser = zen", txt)
        self.assertLessEqual(len(txt), 2400)


if __name__ == "__main__":
    unittest.main(verbosity=1)
