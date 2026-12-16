#!/usr/bin/env python3
"""Offline tests: visible page elements from the browser control (CDP) reach perception's observation.

The DevTools transport is stubbed (no browser, no port, no compositor). Run:
  cd /usr/local/lib/obuntu && python3 -m unittest computer.browser_cdp_tests
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import unittest
from unittest import mock

from computer import browser_cdp as B
from computer import perception as P

CHROME = {"class": "google-chrome", "title": "Shop - Google Chrome", "x": 0, "y": 0, "w": 1280, "h": 800,
          "focused": True, "workspace": "1"}
ZEN = {"class": "zen", "title": "Shop — Zen", "x": 0, "y": 0, "w": 1280, "h": 800, "focused": True, "workspace": "1"}


def _items(n: int) -> list[dict]:
    return [{"id": f"b{i}", "role": "link" if i % 2 else "button", "name": f"Item {i}", "value": "",
             "x": 10, "y": 20 * i, "w": 120, "h": 18, "focused": False, "checked": None,
             "sensitive": False, "editable": False} for i in range(1, n + 1)]


class _FakeSocket:
    """Stands in for _LoopbackWebSocket: answers the one Runtime.evaluate call with canned page data."""
    items: list[dict] = []

    def __init__(self, *a, **k):
        pass

    def __enter__(self):
        return self

    def __exit__(self, *a):
        return False

    def call(self, method, params):
        return {"result": {"value": {"title": "Shop", "url": "https://shop.example/", "vw": 1280, "vh": 720,
                                     "outerW": 1280, "outerH": 800, "items": list(self.items)}}}


class CdpObservationTests(unittest.TestCase):
    def _observe(self, window: dict, items: list[dict], cdp_up: bool = True):
        _FakeSocket.items = items
        patches = [
            mock.patch.object(P, "_agentd_snapshot", return_value=None),
            mock.patch.object(P, "get_hyprland_context", return_value=(
                [{"name": "DP-1", "x": 0, "y": 0, "width": 1280, "height": 800, "scale": 1, "focused": True}],
                [], dict(window), (0, 0))),
            mock.patch.object(P, "collect_atspi_elements", return_value=[]),
            mock.patch.object(P, "clipboard_state", return_value=({}, "")),
            mock.patch.object(B, "_cdp_policy_enabled", return_value=True),
            mock.patch.object(B, "discover_cdp_port", return_value=9222 if cdp_up else None),
            mock.patch.object(B, "list_tabs", return_value=[{
                "index": 1, "id": "T1", "title": "Shop", "url": "https://shop.example/",
                "ws": "ws://127.0.0.1:9222/devtools/page/T1", "port": 9222}] if cdp_up else []),
            mock.patch.object(B, "_LoopbackWebSocket", _FakeSocket),
        ]
        for p in patches:
            p.start()
            self.addCleanup(p.stop)
        return P.observe_desktop(tier="atspi", max_elements=80)

    def test_visible_page_elements_reach_the_observation(self):
        st = self._observe(CHROME, _items(3))
        cdp = [e for e in st.elements if e.source == "cdp"]
        self.assertEqual(len(cdp), 3)
        self.assertIn("cdp", st.tiers_used)
        first = cdp[0]
        self.assertEqual((first.role, first.name), ("link", "Item 1"))
        self.assertEqual(first.rect.y, 100)  # page y 20 + top chrome (outer 800 - inner 720)
        self.assertEqual(first.rect.w, 120)

    def test_page_elements_are_capped(self):
        st = self._observe(CHROME, _items(60))
        cdp = [e for e in st.elements if e.source == "cdp"]
        self.assertLessEqual(len(cdp), 45)
        self.assertGreater(len(cdp), 0)

    def test_without_cdp_nothing_changes(self):
        st = self._observe(CHROME, _items(3), cdp_up=False)
        self.assertFalse([e for e in st.elements if e.source == "cdp"])
        self.assertNotIn("cdp", st.tiers_used)

    def test_firefox_family_window_never_uses_cdp(self):
        st = self._observe(ZEN, _items(3))
        self.assertFalse([e for e in st.elements if e.source == "cdp"])
        self.assertFalse(B.is_chromium_window(ZEN["class"]))


if __name__ == "__main__":
    unittest.main()
