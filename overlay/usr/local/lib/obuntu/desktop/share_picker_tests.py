"""Tests for /usr/local/bin/obuntu-share-picker: the screen-share picker the Hyprland portal runs.
They load the script as a module and replace everything that would reach a session (journal,
D-Bus, hyprctl, the shell, a menu program), so nothing here needs a display.

    python3 -m unittest desktop.share_picker_tests     (from /usr/local/lib/obuntu)
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import contextlib
import importlib.machinery
import importlib.util
import io
import json
import os
import re
import tempfile
import unittest
from pathlib import Path
from unittest import mock

BIN = Path(__file__).resolve().parents[2].parent / "bin"
QS = Path(__file__).resolve().parents[4] / "share/obuntu/quickshell"
SCRIPT = BIN / "obuntu-share-picker"


def load():
    loader = importlib.machinery.SourceFileLoader("obuntu_share_picker", str(SCRIPT))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


MONS = [{"name": "eDP-1", "description": "Built-in", "width": 2880, "height": 1800, "scale": 1.5, "transform": 0, "x": 0, "y": 0, "focused": True},
        {"name": "DP-2", "description": "Dell", "width": 1080, "height": 1920, "scale": 1.0, "transform": 1, "x": 1920, "y": 0, "focused": False}]
WINLIST = ("1234567[HC>]org.mozilla.firefox[HT>]Home — Mozilla Firefox[HE>]94152203011200[HA>]"
           "42[HC>]foot[HT>]vim notes[HE>]0[HA>]")


class Sandbox(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.sp = load()
        self.sp.STORE = Path(self.tmp.name) / "screen-share.json"
        os.environ["XDG_RUNTIME_DIR"] = self.tmp.name
        self.calls = []

    def tearDown(self):
        self.tmp.cleanup()

    def stub(self, app="org.mozilla.firefox", mons=MONS, shell=None, menu=None):
        """No session: the asking app, the monitors, the shell and the plain menu are all stand-ins."""
        sp = self.sp
        sp.requesting_app = lambda: app
        sp.hypr_monitors = lambda: mons
        sp.ask_shell = lambda spec, timeout=0: (self.calls.append(("shell", spec)) or shell)
        sp.ask_menu = lambda spec: (self.calls.append(("menu", spec)) or (menu if menu is not None else {"ok": False}))

    def run_pick(self, argv=None, env=None):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            rc = self.sp.pick(argv or [], env if env is not None else {"XDPH_WINDOW_SHARING_LIST": WINLIST})
        return rc, out.getvalue()


class SelectionFormat(Sandbox):
    def test_screen_window_region_and_restore_flag(self):
        f = self.sp.format_selection
        self.assertEqual(f("screen", False, screen="eDP-1"), "/screen:eDP-1")
        self.assertEqual(f("screen", True, screen="eDP-1"), "r/screen:eDP-1")
        self.assertEqual(f("window", False, handle=1234567), "/window:1234567")
        self.assertEqual(f("window", True, handle=1234567), "r/window:1234567")
        self.assertEqual(f("region", False, screen="DP-2", region={"x": 10, "y": 20, "w": 300, "h": 200}), "/region:DP-2@10,20,300,200")
        self.assertEqual(f("region", True, screen="DP-2", region={"x": 0, "y": 0, "w": 64, "h": 64}), "r/region:DP-2@0,0,64,64")

    def test_the_portal_can_parse_what_we_print(self):
        # xdph: flags up to '/', then 'screen:<name>' (it drops the last character, the newline),
        # 'window:<u32>' or 'region:<name>@x,y,w,h' (std::stoi each, comma separated)
        sel = self.sp.format_selection("region", True, screen="HDMI-A-1", region={"x": 5, "y": 6, "w": 7, "h": 8})
        line = "[SELECTION]" + sel + "\n"
        flags, rest = line[11:].split("/", 1)
        self.assertEqual(flags, "r")
        m = re.fullmatch(r"region:([^@]+)@(\d+),(\d+),(\d+),(\d+)\n", rest)
        self.assertEqual(m.groups(), ("HDMI-A-1", "5", "6", "7", "8"))

    def test_incomplete_choices_are_nothing(self):
        f = self.sp.format_selection
        self.assertEqual(f("screen"), "")
        self.assertEqual(f("window", handle=0), "")
        self.assertEqual(f("region", screen="DP-2", region={"x": 1, "y": 1, "w": 0, "h": 5}), "")
        self.assertEqual(f("region", screen="", region={"x": 1, "y": 1, "w": 5, "h": 5}), "")
        self.assertEqual(f("other", screen="x"), "")
        self.assertEqual(self.sp.selection_from_answer({"ok": False, "kind": "screen", "screen": "eDP-1"}), "")
        self.assertEqual(self.sp.selection_from_answer(None), "")

    def test_region_is_never_negative(self):
        self.assertEqual(self.sp.format_selection("region", False, screen="a", region={"x": -4, "y": -9, "w": 10, "h": 10}), "/region:a@0,0,10,10")


class WhatThePortalSends(Sandbox):
    def test_window_list(self):
        w = self.sp.parse_window_list(WINLIST)
        self.assertEqual([x["handle"] for x in w], [1234567, 42])
        self.assertEqual(w[0]["class"], "org.mozilla.firefox")
        self.assertEqual(w[0]["title"], "Home — Mozilla Firefox")
        self.assertEqual(w[0]["addr"], format(94152203011200, "x"))     # decimal address -> hex for the shell
        self.assertEqual(w[1]["addr"], "")                              # 0 = no Hyprland window
        self.assertEqual(self.sp.parse_window_list(""), [])
        self.assertEqual(self.sp.parse_window_list("garbage"), [])

    def test_screens_use_logical_sizes(self):
        s = self.sp.screens_from(MONS + [{"description": "no name"}, "bad"])
        self.assertEqual([(x["name"], x["w"], x["h"]) for x in s], [("eDP-1", 1920, 1200), ("DP-2", 1920, 1080)])   # scaled; rotated
        self.assertTrue(s[0]["focused"])
        self.assertEqual(s[1]["x"], 1920)

    def test_requester_from_the_portal_log(self):
        log = "[screencopy] | appid: \n[screencopy] | appid: org.mozilla.firefox\n[screencopy] | appid: \n"
        self.assertEqual(self.sp.app_from_log(log), "org.mozilla.firefox")
        # a blank app id must not swallow the next log line ("[LOG]") as its value
        self.assertEqual(self.sp.log_appids("[LOG] [screencopy]  | /org/freedesktop/portal/desktop/request/1_9/t0\n[LOG] [screencopy]  | appid: \n[LOG] [screencopy] x\n"), {})
        self.assertEqual(self.sp.app_from_log("[LOG] [screencopy]  | appid: \n[LOG] [screencopy] x\n"), "")
        self.assertEqual(self.sp.app_from_log(""), "")

    def test_log_app_ids_belong_to_their_own_sender(self):
        log = ("[LOG] [screencopy]  | /org/freedesktop/portal/desktop/request/1_10/t0\n[LOG] [screencopy]  | appid: org.a.A\n"
               "[LOG] [screencopy]  | /org/freedesktop/portal/desktop/request/1_22/t0\n[LOG] [screencopy]  | appid: \n")
        self.assertEqual(self.sp.log_appids(log), {"1_10": "org.a.A"})

    def _bus(self, tree=None, journal="", pid=None):
        """Stand-ins for the session bus: `tree` = pending request paths (None = bus unreachable)."""
        pid = pid or os.getpid()

        def fake_run(cmd, **kw):
            if cmd[0] == "journalctl":
                return mock.Mock(stdout=journal, returncode=0)
            if cmd[:3] == ["busctl", "--user", "tree"]:
                if tree is None:
                    raise OSError("no bus")
                return mock.Mock(stdout="\n".join(tree), returncode=0)
            return mock.Mock(stdout=f"u {pid}\n", returncode=0)
        return mock.patch.object(self.sp.subprocess, "run", fake_run)

    def test_requester_is_whoever_has_a_request_pending(self):
        comm = Path(f"/proc/{os.getpid()}/comm").read_text().strip()
        with self._bus(tree=["/org/freedesktop/portal/desktop/request/1_234/t1"]):
            self.assertEqual(self.sp._requesting_app_once(), "exe:" + comm)

    def test_the_portal_app_id_of_that_sender_wins_and_old_log_lines_never_do(self):
        journal = ("[LOG] [screencopy]  | /org/freedesktop/portal/desktop/request/1_10/t0\n[LOG] [screencopy]  | appid: org.old.Remembered\n"
                   "[LOG] [screencopy]  | /org/freedesktop/portal/desktop/request/1_22/t0\n[LOG] [screencopy]  | appid: org.new.Asker\n")
        with self._bus(tree=["/org/freedesktop/portal/desktop/request/1_22/t0"], journal=journal):
            self.assertEqual(self.sp._requesting_app_once(), "org.new.Asker")
        # the asker has no id in the log: it is NOT given the id of an earlier request in the log
        with self._bus(tree=["/org/freedesktop/portal/desktop/request/1_33/t0"], journal=journal):
            self.assertTrue(self.sp._requesting_app_once().startswith("exe:"))

    def test_two_requests_at_once_or_none_means_not_sure(self):
        with self._bus(tree=["/org/freedesktop/portal/desktop/request/1_1/t0", "/org/freedesktop/portal/desktop/request/1_2/t0"]):
            self.assertEqual(self.sp._requesting_app_once(), "")
        with self._bus(tree=[]):
            self.assertEqual(self.sp._requesting_app_once(), "")

    def test_no_bus_falls_back_to_the_journal(self):
        journal = "[LOG] [screencopy]  | /org/freedesktop/portal/desktop/request/1_5/t0\n[LOG] [screencopy]  | appid: org.x.X\n"
        with self._bus(tree=None, journal=journal):
            self.assertEqual(self.sp._requesting_app_once(), "org.x.X")

    def test_systemd_app_scope_names_the_app(self):
        scope = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-org.mozilla.firefox-4321.scope\n"
        real = Path.read_text
        with self._bus(), mock.patch.object(Path, "read_text", lambda self_, *a, **k: scope if self_.name == "cgroup" else real(self_, *a, **k)):
            self.assertEqual(self.sp._app_of_sender("1_234"), "org.mozilla.firefox")

    def test_requester_when_the_bus_and_journal_are_unreadable(self):
        with mock.patch.object(self.sp.subprocess, "run", side_effect=OSError):
            self.assertEqual(self.sp._requesting_app_once(), "")
            self.assertEqual(self.sp._app_of_sender("1_2"), "")

    def test_readable_names_when_the_shell_has_none(self):
        self.assertEqual(self.sp.app_label("org.mozilla.firefox"), "firefox")
        self.assertEqual(self.sp.app_label("exe:chrome-remote_desktop"), "chrome remote desktop")
        self.assertEqual(self.sp.app_label("google-chrome"), "google chrome")


class Choosing(Sandbox):
    def test_a_screen_with_remember_is_printed_stored_and_skips_the_picker_next_time(self):
        self.stub(shell={"ok": True, "kind": "screen", "screen": "eDP-1", "remember": True})
        rc, out = self.run_pick()
        self.assertEqual((rc, out), (0, "[SELECTION]r/screen:eDP-1\n"))
        self.assertEqual(self.sp.load()["apps"]["org.mozilla.firefox"]["selection"], "r/screen:eDP-1")
        self.calls.clear()
        rc, out = self.run_pick()
        self.assertEqual((rc, out), (0, "[SELECTION]r/screen:eDP-1\n"))
        self.assertEqual(self.calls, [], "a remembered app must not see any picker")

    def test_a_remembered_screen_that_is_gone_asks_again(self):
        self.sp.save({"apps": {"org.mozilla.firefox": {"selection": "r/screen:DP-9"}}})
        self.stub(shell={"ok": False})
        rc, out = self.run_pick()
        self.assertEqual((rc, out), (1, ""))
        self.assertEqual(len(self.calls), 1)

    def test_window_and_region_are_not_remembered_for_next_time(self):
        self.stub(shell={"ok": True, "kind": "window", "handle": 1234567, "remember": True})
        self.assertEqual(self.run_pick(), (0, "[SELECTION]r/window:1234567\n"))
        self.assertEqual(self.sp.load()["apps"], {})
        self.stub(shell={"ok": True, "kind": "region", "screen": "DP-2", "remember": False,
                         "region": {"screen": "DP-2", "x": 1, "y": 2, "w": 30, "h": 40}})
        self.assertEqual(self.run_pick(), (0, "[SELECTION]/region:DP-2@1,2,30,40\n"))
        self.assertEqual(self.sp.load()["apps"], {})

    def test_screen_without_remember_is_not_stored(self):
        self.stub(shell={"ok": True, "kind": "screen", "screen": "eDP-1", "remember": False})
        self.assertEqual(self.run_pick(), (0, "[SELECTION]/screen:eDP-1\n"))
        self.assertEqual(self.sp.load()["apps"], {})

    def test_unknown_app_is_never_stored(self):
        self.stub(app="", shell={"ok": True, "kind": "screen", "screen": "eDP-1", "remember": True})
        self.assertEqual(self.run_pick()[0], 0)
        self.assertEqual(self.sp.load()["apps"], {})

    def test_cancel_prints_nothing(self):
        self.stub(shell={"ok": False})
        self.assertEqual(self.run_pick(), (1, ""))
        self.stub(shell={"ok": True, "kind": "window", "handle": 0})
        self.assertEqual(self.run_pick(), (1, ""))

    def test_the_request_names_the_app_and_lists_what_can_be_shared(self):
        self.stub(shell={"ok": False})
        self.run_pick(["--allow-token"])
        spec = self.calls[0][1]
        self.assertEqual(spec["app"], "org.mozilla.firefox")
        self.assertEqual([s["name"] for s in spec["screens"]], ["eDP-1", "DP-2"])
        self.assertEqual(len(spec["windows"]), 2)
        self.assertTrue(spec["remember"])             # xdph's allow_token_by_default
        self.assertTrue(spec["rememberable"])
        self.calls.clear()
        self.run_pick([])
        self.assertFalse(self.calls[0][1]["remember"])

    def test_no_shell_uses_the_plain_menu(self):
        self.stub(shell=None, menu={"ok": True, "kind": "window", "handle": 42, "remember": False})
        self.assertEqual(self.run_pick(), (0, "[SELECTION]/window:42\n"))
        self.assertEqual([c[0] for c in self.calls], ["shell", "menu"])

    def test_no_shell_and_no_menu_shares_nothing(self):
        self.stub(shell=None, menu=None)
        self.assertEqual(self.run_pick(), (1, ""))

    def test_the_log_has_app_and_outcome_only(self):
        self.stub(shell={"ok": True, "kind": "window", "handle": 42, "remember": False})
        self.run_pick()
        log = (Path(self.tmp.name) / "obuntu" / "share-picker.log").read_text()
        self.assertIn("app=org.mozilla.firefox", log)
        self.assertIn("result=window", log)
        self.assertNotIn("Mozilla", log)
        self.assertNotIn("vim notes", log)


class PlainMenu(Sandbox):
    SPEC = {"app": "x", "remember": False, "screens": [{"name": "eDP-1", "desc": "Built-in", "w": 1920, "h": 1080, "x": 0, "y": 0},
                                                       {"name": "DP-2", "desc": "", "w": 1080, "h": 1920, "x": 1920, "y": 100}],
            "windows": [{"handle": 7, "class": "foot", "title": "vim", "addr": ""}]}

    def test_entries(self):
        rows = self.sp.menu_entries(self.SPEC, True)
        self.assertEqual([a["kind"] for _, a in rows], ["screen", "screen", "window", "region"])
        self.assertEqual(len(self.sp.menu_entries(self.SPEC, False)), 3)

    def test_menu_choice_and_region_coordinates_are_screen_relative(self):
        sp = self.sp
        picked = {"label": ""}

        def fake_run(cmd, **kw):
            if cmd[0] == "slurp":
                return mock.Mock(stdout="DP-2 1950 130 400 300\n")
            picked["input"] = kw.get("input", "")
            return mock.Mock(stdout=picked["label"] + "\n", returncode=0)
        env = {"WAYLAND_DISPLAY": "wayland-9"}
        with mock.patch.dict(os.environ, env), mock.patch.object(sp.shutil, "which", lambda n: "/usr/bin/" + n), \
                mock.patch.object(sp.subprocess, "run", fake_run):
            picked["label"] = "Region: drag an area…"
            ans = sp.ask_menu(self.SPEC)
            self.assertEqual(sp.selection_from_answer(ans), "/region:DP-2@30,30,400,300")
            picked["label"] = [l for l, _ in sp.menu_entries(self.SPEC, True)][0]
            self.assertEqual(sp.selection_from_answer(sp.ask_menu(self.SPEC)), "/screen:eDP-1")
            picked["label"] = "something else"
            self.assertFalse(sp.ask_menu(self.SPEC)["ok"])

    def test_no_menu_program_is_a_cancel(self):
        with mock.patch.dict(os.environ, {"WAYLAND_DISPLAY": "wayland-9"}), mock.patch.object(self.sp.shutil, "which", lambda n: None):
            self.assertFalse(self.sp.ask_menu(self.SPEC)["ok"])


class NoStockPicker(Sandbox):
    """The Qt picker ships inside the portal package and can't be uninstalled; it must never run."""

    def test_the_script_never_mentions_it(self):
        src = SCRIPT.read_text()
        self.assertNotIn("hyprland-share-picker", src)
        self.assertFalse(hasattr(self.sp, "STOCK"))

    def test_no_path_launches_it(self):
        launched = []

        def spy(cmd, *a, **kw):
            launched.append(list(cmd) if isinstance(cmd, (list, tuple)) else [cmd])
            return mock.Mock(stdout="", stderr="", returncode=1)
        sp = self.sp
        with mock.patch.object(sp.subprocess, "run", spy), mock.patch.object(sp.subprocess, "Popen", spy), \
                mock.patch.dict(os.environ, {"WAYLAND_DISPLAY": "wayland-9"}), mock.patch.object(sp.time, "sleep", lambda s: None):
            sp.requesting_app = lambda: "app"
            for shell_present in (True, False):
                for tools in (True, False):
                    with mock.patch.object(sp.shutil, "which", lambda n, t=tools, s=shell_present: ("/usr/bin/" + n) if (n == "qs" and s) or (n != "qs" and t) else None):
                        try:
                            sp.pick([], {"XDPH_WINDOW_SHARING_LIST": WINLIST})
                        except SystemExit:
                            pass
        self.assertTrue(launched)
        for cmd in launched:
            self.assertNotIn("share-picker", " ".join(cmd).replace("obuntu-share-picker", ""))
            self.assertNotIn("hyprland-share-picker", " ".join(cmd))


class Manager(Sandbox):
    def test_list_json_and_forget(self):
        self.sp.save({"apps": {"a.b.c": {"selection": "r/screen:eDP-1", "since": "2026-12-16 10:00"}, "exe:x": {"selection": "r/screen:DP-2"}}})
        out = io.StringIO()
        with contextlib.redirect_stdout(out), mock.patch.object(self.sp.sys, "argv", ["x", "list", "--json"]):
            self.sp.main()
        rows = json.loads(out.getvalue())
        self.assertEqual([(r["app"], r["screen"]) for r in rows], [("a.b.c", "eDP-1"), ("exe:x", "DP-2")])
        with mock.patch.object(self.sp.sys, "argv", ["x", "forget", "a.b.c"]):
            self.sp.main()
        self.assertEqual(list(self.sp.load()["apps"]), ["exe:x"])
        with mock.patch.object(self.sp.sys, "argv", ["x", "forget-all"]):
            self.sp.main()
        self.assertEqual(self.sp.load()["apps"], {})
        self.assertEqual(oct(self.sp.STORE.stat().st_mode & 0o777), "0o600")


class ShellSide(unittest.TestCase):
    def test_the_picker_is_wired_into_the_shell_and_answers_the_same_ipc(self):
        shell = (QS / "shell.qml").read_text() + (QS / "Late.qml").read_text()
        self.assertIn("SharePicker {", shell)
        self.assertRegex(shell, r"roots: \[[^\]]*sharePicker")
        qml = (QS / "overlays/SharePicker.qml").read_text()
        self.assertIn('target: "sharepicker"', qml)
        for fn in ("ask", "cancel", "active"):
            self.assertRegex(qml, r"function %s\(" % fn)
        script = SCRIPT.read_text()
        self.assertIn('"sharepicker"', script)
        for fn in ('"ask"', '"active"', '"cancel"'):
            self.assertIn(fn, script)

    def test_thumbnails_only_while_it_is_open(self):
        qml = (QS / "overlays/SharePicker.qml").read_text()
        self.assertIn("active: th.active", qml)
        self.assertIn("active: sp.shown", qml)
        self.assertNotIn("saveToFile", qml)
        self.assertNotIn("grabToImage", qml)

    def test_the_migration_still_points_the_portal_at_us(self):
        m = (QS.parent / "migrations/20261216150000-share-picker-remember.sh").read_text()
        self.assertIn("custom_picker_binary = /usr/local/bin/obuntu-share-picker", m)


if __name__ == "__main__":
    unittest.main()
