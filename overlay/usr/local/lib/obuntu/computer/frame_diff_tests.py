#!/usr/bin/env python3
"""Offline tests for computer.frame_diff (adaptive visual token reduction & dirty-rect diffing)."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import os
import pathlib
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

from computer import Rect, ScreenState, UIElement  # noqa: E402
from computer import frame_diff as FD  # noqa: E402
from computer import local_models as LM  # noqa: E402
from computer import pilot_loop as PL  # noqa: E402
from computer import providers as P  # noqa: E402


def _rich_state(n: int = 10) -> ScreenState:
    els = [
        UIElement(id=f"e{i}", role="push button", name=f"Btn {i}", rect=Rect(10, i * 30, 80, 24),
                  clickable=True, source="atspi")
        for i in range(n)
    ]
    return ScreenState(
        timestamp=0.0,
        monitors=[{"x": 0, "y": 0, "w": 1920, "h": 1080, "focused": True}],
        windows=[{"address": "0x1", "class": "thunar", "title": "Files", "workspace": "1",
                  "x": 0, "y": 0, "w": 1920, "h": 1080}],
        active_window={"address": "0x1", "class": "thunar", "title": "Files", "workspace": "1",
                       "x": 0, "y": 0, "w": 1920, "h": 1080},
        cursor=(0, 0), elements=els, tiers_used=["atspi"],
    )


class FrameDiffTests(unittest.TestCase):
    def test_identical_localized_and_full_screen_diffs(self):
        from PIL import Image, ImageDraw  # type: ignore

        with tempfile.TemporaryDirectory() as d:
            p1 = pathlib.Path(d) / "f1.png"
            p2 = pathlib.Path(d) / "f2.png"
            p3 = pathlib.Path(d) / "f3.png"
            p4 = pathlib.Path(d) / "f4.png"

            im1 = Image.new("RGB", (1920, 1080), (30, 30, 30))
            im1.save(p1)
            im1.save(p2)  # identical

            im3 = im1.copy()
            ImageDraw.Draw(im3).rectangle((960, 540, 1344, 756), fill=(240, 240, 240))  # ~4% localized box
            im3.save(p3)

            im4 = Image.new("RGB", (1920, 1080), (220, 220, 220))  # 100% full screen change
            im4.save(p4)

            tr = FD.FrameTracker()
            d1 = tr.compare(str(p1))
            self.assertFalse(d1.has_prev)
            self.assertEqual(d1.note(), "")

            d2 = tr.compare(str(p2))
            self.assertTrue(d2.unchanged)
            self.assertFalse(d2.localized)
            self.assertEqual(d2.note(), "")

            d3 = tr.compare(str(p3))
            self.assertFalse(d3.unchanged)
            self.assertTrue(d3.localized)
            self.assertIsNotNone(d3.bbox_norm)
            x0, y0, x1, y1 = d3.bbox_norm
            self.assertTrue(480 <= x0 <= 520 and 480 <= y0 <= 520, d3.bbox_norm)
            self.assertTrue(680 <= x1 <= 720 and 680 <= y1 <= 720, d3.bbox_norm)
            self.assertIn("CHANGED REGION:", d3.note())

            d4 = tr.compare(str(p4))
            self.assertFalse(d4.unchanged)
            self.assertFalse(d4.localized)
            self.assertEqual(d4.note(), "")

            tr.clear()
            self.assertIsNone(tr._prev)

    def test_choose_max_edge_adapts_to_rich_tree_and_falls_back_on_thin_or_look_next(self):
        be = P.LocalVisionPilot()
        rich = _rich_state(10)
        thin = _rich_state(2)

        # Off by default -> always full edge
        with mock.patch.dict(os.environ, {"OBUNTU_PILOT_ADAPTIVE_VISION": ""}, clear=False):
            self.assertEqual(FD.choose_max_edge(be, rich), 1280)

        # Enabled -> compact on rich interactive tree, full on thin tree, static text, native image-pixel backends, or look_next
        static_only = ScreenState(
            timestamp=0.0, monitors=[], windows=[], active_window={}, cursor=(0, 0),
            elements=[
                UIElement(id=f"l{i}", role="label", name=f"Heading {i}", rect=Rect(10, i * 20, 200, 18),
                          clickable=False, editable=False, source="atspi")
                for i in range(12)
            ],
            tiers_used=["atspi"],
        )
        anth = P.AnthropicComputerUse()
        with mock.patch.dict(os.environ, {"OBUNTU_PILOT_ADAPTIVE_VISION": "1", "OBUNTU_PILOT_RICH_EDGE": "768"}):
            self.assertEqual(FD.choose_max_edge(be, rich), 768)
            self.assertEqual(FD.choose_max_edge(be, thin), 1280)
            self.assertEqual(FD.choose_max_edge(be, static_only), 1280, "static labels alone must not downscale")
            self.assertEqual(FD.choose_max_edge(anth, rich), anth.max_image_edge, "image-pixel native backends keep fixed edge")
            self.assertEqual(FD.choose_max_edge(be, rich, look_next=True), 1280)
            # Thin tree but unchanged screen -> compact edge
            unch = FD.DiffSummary(changed_ratio=0.0, bbox_norm=None, has_prev=True)
            self.assertEqual(FD.choose_max_edge(be, thin, diff=unch), 768)

    def test_encode_for_backend_honours_max_edge_override(self):
        from PIL import Image  # type: ignore

        be = P.LocalVisionPilot()
        with tempfile.TemporaryDirectory() as d:
            p = pathlib.Path(d) / "shot.png"
            Image.new("RGB", (1920, 1080), (50, 60, 70)).save(p)
            _b1, w1, h1, _m1 = PL._encode_for_backend(str(p), be)
            _b2, w2, h2, _m2 = PL._encode_for_backend(str(p), be, max_edge=768)
            self.assertEqual((w1, h1), (1280, 720))
            self.assertEqual((w2, h2), (768, 432))

    def test_pilot_profile_honours_image_min_tokens_env_override(self):
        with mock.patch.dict(os.environ, {"OBUNTU_PILOT_IMAGE_MIN_TOKENS": "256"}):
            prof = LM.pilot_profile(vram_gb=8.0, ram_gb=32.0, cpus=8)
            self.assertEqual(prof["image_min_tokens"], 256)
            self.assertEqual(prof["image_max_tokens"], 2116)
        with mock.patch.dict(os.environ, {"OBUNTU_PILOT_IMAGE_MIN_TOKENS": ""}, clear=False):
            prof2 = LM.pilot_profile(vram_gb=8.0, ram_gb=32.0, cpus=8)
            self.assertEqual(prof2["image_min_tokens"], 1024)

    def test_run_native_task_downscales_rich_tree_and_keeps_full_screenshot_path(self):
        from PIL import Image, ImageDraw  # type: ignore

        class FakeHud:
            def __init__(self):
                self.extra = {}
            def update(self, **_k): pass
            def hide_for_capture(self, _h): pass
            def flash_and_clear(self, *_a, **_k): pass

        class FakeAct:
            def click_element(self, *_a, **_k): return True, "clicked"
            def click(self, *_a, **_k): return True, "clicked"

        class FakeMon:
            aborted = False
            reason = ""
            def is_paused(self): return False
            def mark_ai_cursor_move(self, *_a, **_k): pass
            def sync_cursor_baseline(self): pass
            def request_pause(self, *_a, **_k): pass

        seen_obs = []
        class FakeLocal(P.PilotProvider):
            id = "local-vlm"
            label = "local"
            kind = "local"
            needs_screenshot = True
            coordinate_space = "normalized"
            max_image_edge = 1280
            def _ready(self): return True, "ok"
            def _step(self, session, obs):
                seen_obs.append((obs.geometry.image_w, obs.geometry.image_h, bool(obs.screenshot_path), obs.a11y_text))
                if session.steps == 0:
                    return P.StepResult(actions=[P.PilotAction(kind="click", x=20, y=15, say="Click Btn 0")], label="local")
                return P.StepResult(actions=[], done=True, message="done", label="local")

        with tempfile.TemporaryDirectory() as d:
            shots = []
            im1 = Image.new("RGB", (1920, 1080), (20, 20, 20))
            im2 = im1.copy()
            ImageDraw.Draw(im2).rectangle((100, 100, 300, 250), fill=(250, 250, 250))
            idx = [0]

            def fake_capture(mon):
                p = pathlib.Path(d) / f"s{idx[0]}.png"
                (im1 if idx[0] == 0 else im2).save(p)
                idx[0] += 1
                shots.append(str(p))
                return str(p), Rect(0, 0, 1920, 1080)

            pol = {"computer": {"adaptive_vision": True, "verify": False, "ground_mode": "off"}}
            res = PL.run_native_task(
                "Click Btn 0", FakeLocal(), "", policy=pol, confirm_enabled=False,
                hud=FakeHud(), actuator=FakeAct(), monitor=FakeMon(), steps_limit=4,
                observe_override=lambda **_k: _rich_state(10), capture=fake_capture, sleep=lambda _s: None,
            )
            self.assertEqual(res["status"], "done")
            self.assertEqual(len(seen_obs), 2)
            # Both steps sent compact 768x432 global images while preserving full-res screenshot_path
            self.assertEqual(seen_obs[0][:3], (768, 432, True))
            self.assertEqual(seen_obs[1][:3], (768, 432, True))
            self.assertIn("CHANGED REGION:", seen_obs[1][3])


if __name__ == "__main__":
    unittest.main(verbosity=1)
