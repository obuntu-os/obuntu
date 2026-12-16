"""Unit tests for computer/perception.py's settled screen capture (no display, grim or Hyprland).

    cd overlay/usr/local/lib/obuntu && python3 -m unittest -q computer.perception_tests
"""
from __future__ import annotations

import os
import pathlib
import tempfile
import unittest
from unittest import mock

from computer import Rect, perception


class FakeScreen:
    """Each capture writes a file whose 'picture' is the next frame; dhash reads it back."""

    def __init__(self, frames: list[str], tmp: str) -> None:
        self.frames, self.tmp, self.shots, self.n = list(frames), tmp, [], 0

    def capture(self, region):
        frame = self.frames[min(self.n, len(self.frames) - 1)]
        self.n += 1
        path = os.path.join(self.tmp, f"shot{self.n}.png")
        pathlib.Path(path).write_text(frame)
        self.shots.append(path)
        return path, region or Rect(0, 0, 100, 100)

    @staticmethod
    def dhash(path: str) -> str:
        return pathlib.Path(path).read_text()


HUB = "ffff0000ffff0000"      # the AI Hub still fading out
FADING = "ffff0000ffff0030"   # same picture, 2 bits off (fade step)
DESKTOP = "0000ffff0000ffff"  # what is really on screen


class CaptureSettledTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="perc-")
        self.sleeps: list[float] = []

    def tearDown(self):
        for p in pathlib.Path(self.tmp).iterdir():
            p.unlink()
        os.rmdir(self.tmp)

    def run_capture(self, frames, settled_ms=None):
        scr = FakeScreen(frames, self.tmp)
        path, _ = perception.capture_settled(Rect(0, 0, 100, 100), settled_ms=settled_ms, capture=scr.capture,
                                             dhash=scr.dhash, sleep=self.sleeps.append)
        return scr, path

    def test_stale_frame_after_hub_closes_is_not_returned(self):
        # Live-check bug: computer_observe OCR'd the AI Hub after it had closed.
        scr, path = self.run_capture([HUB, DESKTOP, DESKTOP])
        self.assertEqual(scr.dhash(path), DESKTOP)
        self.assertEqual(scr.n, 3)
        self.assertEqual([p for p in scr.shots if os.path.exists(p)], [path])   # older shots deleted

    def test_still_screen_costs_one_extra_shot(self):
        scr, path = self.run_capture([DESKTOP, DESKTOP])
        self.assertEqual(scr.n, 2)
        self.assertEqual(self.sleeps, [perception.CONFIRM_GAP_S])

    def test_small_change_counts_as_still(self):
        scr, _ = self.run_capture([HUB, FADING, DESKTOP])
        self.assertEqual(scr.n, 2)

    def test_never_settles_gives_up(self):
        frames = [f"{i:016x}" * 1 for i in (0x0, 0xffff, 0xffff0000, 0xffff00000000, 0xff00ff00ff00ff00)]
        scr, path = self.run_capture(frames)
        self.assertEqual(scr.n, perception.CONFIRM_MAX_SHOTS)
        self.assertEqual(scr.dhash(path), frames[perception.CONFIRM_MAX_SHOTS - 1])

    def test_agent_layer_waits_out_the_animation_then_one_shot(self):
        scr, _ = self.run_capture([DESKTOP], settled_ms=100)
        self.assertEqual(scr.n, 1)
        self.assertAlmostEqual(self.sleeps[0], (perception.SETTLE_MS - 100) / 1000.0)

    def test_agent_layer_already_settled_no_wait(self):
        scr, _ = self.run_capture([DESKTOP], settled_ms=5000)
        self.assertEqual((scr.n, self.sleeps), (1, []))

    def test_failed_capture(self):
        path, _ = perception.capture_settled(None, capture=lambda r: ("", Rect(0, 0, 1, 1)), dhash=str,
                                             sleep=self.sleeps.append)
        self.assertEqual((path, self.sleeps), ("", []))

    def test_observe_ocr_uses_settled_capture_with_daemon_hint(self):
        ctx = ([], [], {"address": "0x1", "x": 0, "y": 0, "w": 400, "h": 300, "_settled_ms": 50}, (0, 0))
        seen = {}

        def fake_settled(region, *, settled_ms=None, **kw):
            seen["settled_ms"] = settled_ms
            return "", region
        env = {k: v for k, v in os.environ.items() if k != "WAYLAND_DISPLAY"}   # never read the clipboard
        with mock.patch.dict(os.environ, env, clear=True), \
                mock.patch.object(perception, "_agentd_snapshot", return_value=(ctx, None)), \
                mock.patch.object(perception, "capture_settled", side_effect=fake_settled):
            st = perception.observe_desktop(tier="ocr")
        self.assertEqual(seen["settled_ms"], 50)
        self.assertNotIn("_settled_ms", st.active_window)


if __name__ == "__main__":
    unittest.main()
