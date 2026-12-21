#!/usr/bin/env python3
"""Unit tests for obuntu-mcp's cloud screenshot & confidential-app privacy guards.

Verifies that computer_observe, computer_extract_text, and computer_locate_visual
never capture or leak screenshots or text when Microsoft Teams (or chat, mail, or
password managers) is visible on the active workspace, while allowing normal desktop
apps when confidential apps are on another workspace.

    cd overlay/usr/local/lib/obuntu && python3 -m unittest -q computer.cloud_guard_tests
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import importlib.machinery
import pathlib
import tempfile
import time
import unittest
from unittest import mock

from computer import Rect, ScreenState, UIElement, agent, hypr_ipc, perception
import lockstate
from ai import providers as _ap_repo  # noqa: E402,F401  prefer repo copy over installed /usr/local/lib

BIN = pathlib.Path(__file__).resolve().parents[3] / "bin"
mcp = importlib.machinery.SourceFileLoader("obuntu_mcp_cloud_guard_under_test", str(BIN / "obuntu-mcp")).load_module()


def _win(cls: str, title: str = "", ws: str = "1", addr: str | None = None) -> dict:
    return {
        "address": addr or cls,
        "class": cls,
        "title": title,
        "workspace": ws,
        "x": 0,
        "y": 0,
        "w": 800,
        "h": 600,
    }


def _policy_allow_all() -> dict:
    return {
        "ai": {},
        "computer": {
            "enabled": True,
            "allow_mcp_control": True,
            "require_confirmation": False,
            "allow_clipboard_read": True,
            "redact_pii": True,
        },
    }


class McpCloudGuardTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="obuntu-mcp-cg-")
        self.sess = mcp.ComputerSession()
        self.sess._hud = mock.Mock()
        self.sess._act = mock.Mock()
        self.sess._monitor = None

    def tearDown(self):
        self.tmp.cleanup()

    def _call(self, name: str, args: dict):
        with mock.patch.object(mcp.ap, "load_full_policy", return_value=_policy_allow_all()), \
             mock.patch.object(lockstate, "is_locked", return_value=False), \
             mock.patch.object(self.sess, "_init"):
            return self.sess.call(name, args)

    def test_observe_blocks_teams_before_capture_and_redacts(self):
        teams = _win("teams-for-linux", "Chat | Microsoft Teams", ws="1")
        term = _win("com.mitchellh.ghostty", "~/obuntu", ws="1")
        mons = [{"name": "eDP-1", "focused": True, "workspace": "1"}]

        shot = pathlib.Path(self.tmp.name) / "shot.png"
        som = pathlib.Path(self.tmp.name) / "som.png"
        shot.write_bytes(b"png")
        som.write_bytes(b"png")

        seen_kwargs: dict = {}

        def fake_observe(**kw):
            seen_kwargs.update(kw)
            return ScreenState(
                timestamp=time.time(),
                monitors=mons,
                windows=[teams, term],
                active_window=dict(teams),
                cursor=(10, 10),
                elements=[UIElement(id="e1", role="text", name="Confidential Teams chat", rect=Rect(0, 0, 10, 10))],
                tiers_used=["atspi"],
                screenshot_path=str(shot),
                som_image_path=str(som),
                clipboard_preview="secret-paste",
            )

        with mock.patch.object(perception, "get_hyprland_context", return_value=(mons, [teams, term], teams, (10, 10))), \
             mock.patch.object(perception, "observe_desktop", side_effect=fake_observe):
            out = self._call("computer_observe", {"tier": "full", "include_som": True, "include_clipboard": True})

        self.assertEqual(seen_kwargs.get("tier"), "fast")
        self.assertFalse(seen_kwargs.get("need_som"))
        self.assertFalse(shot.exists(), "screenshot file must be deleted")
        self.assertFalse(som.exists(), "SoM file must be deleted")
        self.assertIn("SCREENSHOT REFUSED:", out)
        self.assertIn("PRIVACY: blocked sensitive app visible: Microsoft Teams", out)
        self.assertNotIn("SOM_IMAGE:", out)
        for leak in ("Confidential Teams chat", "teams-for-linux", "Chat | Microsoft Teams", "secret-paste"):
            self.assertNotIn(leak, out)
        self.assertEqual(self.sess._last_state.elements, [])

    def test_observe_allows_safe_workspace_when_teams_on_other_workspace(self):
        teams = _win("teams-for-linux", "Chat | Microsoft Teams", ws="2")
        term = _win("com.mitchellh.ghostty", "~/obuntu", ws="1")
        mons = [{"name": "eDP-1", "focused": True, "workspace": "1"}]

        som = pathlib.Path(self.tmp.name) / "safe-som.png"
        som.write_bytes(b"png")
        seen_kwargs: dict = {}

        def fake_observe(**kw):
            seen_kwargs.update(kw)
            return ScreenState(
                timestamp=time.time(),
                monitors=mons,
                windows=[term, teams],
                active_window=dict(term),
                cursor=(10, 10),
                elements=[UIElement(id="e1", role="terminal", name="obuntu shell", rect=Rect(0, 0, 10, 10))],
                tiers_used=["atspi", "som"],
                som_image_path=str(som),
            )

        with mock.patch.object(perception, "get_hyprland_context", return_value=(mons, [term, teams], term, (10, 10))), \
             mock.patch.object(perception, "observe_desktop", side_effect=fake_observe):
            out = self._call("computer_observe", {"tier": "full", "include_som": True})

        self.assertEqual(seen_kwargs.get("tier"), "full")
        self.assertTrue(seen_kwargs.get("need_som"))
        self.assertTrue(som.exists())
        self.assertIn(f"SOM_IMAGE: {som}", out)
        self.assertNotIn("SCREENSHOT REFUSED:", out)

    def test_extract_text_refuses_when_teams_visible(self):
        teams = _win("teams-for-linux", "Chat | Microsoft Teams", ws="1")
        mons = [{"name": "eDP-1", "focused": True, "workspace": "1"}]
        self.sess._last_state = ScreenState(
            timestamp=time.time(), monitors=mons, windows=[teams], active_window=dict(teams),
            cursor=(0, 0), elements=[], tiers_used=["atspi"],
        )

        with mock.patch.object(perception, "get_hyprland_context", return_value=(mons, [teams], teams, (0, 0))), \
             mock.patch.object(hypr_ipc, "hypr_request", return_value=teams), \
             mock.patch.object(perception, "extract_screen_text") as ocr:
            out = self._call("computer_extract_text", {})

        self.assertIn("REFUSED:", out)
        self.assertIn("Microsoft Teams", out)
        ocr.assert_not_called()

    def test_locate_visual_refuses_before_observe_when_teams_visible(self):
        teams = _win("teams-for-linux", "Chat | Microsoft Teams", ws="1")
        mons = [{"name": "eDP-1", "focused": True, "workspace": "1"}]
        self.sess._last_state = ScreenState(
            timestamp=time.time(), monitors=mons, windows=[], active_window={},
            cursor=(0, 0), elements=[], tiers_used=["atspi"],
        )

        with mock.patch.object(perception, "get_hyprland_context", return_value=(mons, [teams], teams, (0, 0))), \
             mock.patch.object(perception, "observe_desktop") as obs, \
             mock.patch.object(agent, "locate_visual_with_grounder") as ground:
            out = self._call("computer_locate_visual", {"description": "Send button"})

        self.assertIn("REFUSED:", out)
        self.assertIn("Microsoft Teams", out)
        obs.assert_not_called()
        ground.assert_not_called()
        self.assertIsNone(self.sess._last_state)

    def test_locate_visual_post_observe_race_deletes_files_and_clears_state(self):
        term = _win("com.mitchellh.ghostty", "~/obuntu", ws="1")
        teams = _win("teams-for-linux", "Chat | Microsoft Teams", ws="1")
        mons = [{"name": "eDP-1", "focused": True, "workspace": "1"}]
        shot = pathlib.Path(self.tmp.name) / "race-shot.png"
        shot.write_bytes(b"png")

        self.sess._last_state = ScreenState(
            timestamp=time.time(), monitors=mons, windows=[term], active_window=dict(term),
            cursor=(0, 0), elements=[], tiers_used=["atspi"],
        )
        race_state = ScreenState(
            timestamp=time.time(),
            monitors=mons,
            windows=[term, teams],
            active_window=dict(teams),
            cursor=(0, 0),
            elements=[],
            tiers_used=["atspi", "full"],
            screenshot_path=str(shot),
        )

        with mock.patch.object(perception, "get_hyprland_context", return_value=(mons, [term], term, (0, 0))), \
             mock.patch.object(perception, "observe_desktop", return_value=race_state), \
             mock.patch.object(agent, "locate_visual_with_grounder") as ground:
            out = self._call("computer_locate_visual", {"description": "Submit"})

        self.assertIn("REFUSED:", out)
        self.assertFalse(shot.exists(), "screenshot taken during race must be deleted")
        self.assertIsNone(self.sess._last_state)
        ground.assert_not_called()


if __name__ == "__main__":
    unittest.main()
