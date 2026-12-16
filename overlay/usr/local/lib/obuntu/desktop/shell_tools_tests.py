"""Tests for the small desktop-shell helper commands in /usr/local/bin (notification
history, ...). They load the scripts as modules and replace the calls that would talk
to mako or Hyprland, so nothing here needs a session.

    python3 -m unittest desktop.shell_tools_tests     (from /usr/local/lib/obuntu)
"""
from __future__ import annotations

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


if __name__ == "__main__":
    unittest.main()
