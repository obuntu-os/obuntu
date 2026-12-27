"""Offline unit tests for computer/actor_pointer.py and LocalVisionPilot GroundCascade."""
from __future__ import annotations

import base64
import io
import pathlib
import sys
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
from computer import actor_pointer as AP  # noqa: E402
from computer.providers import Geometry, LocalVisionPilot, Observation, Session  # noqa: E402


class ActorPointerAndCascadeTests(unittest.TestCase):
    def test_format_query_and_softmax_conf(self):
        self.assertEqual(AP.format_query("Click Save", "Geany"), "Click Save | window: Geany")
        self.assertEqual(AP.format_query("Click Save", "none"), "Click Save")
        idx, conf = AP.softmax_conf([-2.0, 5.0, -1.0])
        self.assertEqual(idx, 1)
        self.assertGreater(conf, 0.99)
        self.assertEqual(AP.softmax_conf([]), (-1, 0.0))

    def test_ground_cascade_two_stage_and_three_stage(self):
        from PIL import Image

        im = Image.new("RGB", (2560, 1440), (30, 30, 30))
        buf = io.BytesIO()
        im.save(buf, format="PNG")
        b64 = base64.b64encode(buf.getvalue()).decode()
        obs = Observation(
            screenshot_b64=b64,
            geometry=Geometry(origin_x=0, origin_y=0, width=2560, height=1440, image_w=2560, image_h=1440),
        )
        sess = Session(goal="Click Export", provider_id="local-vlm", model="obuntu-actor-pro")

        # 1. Stage-1 & Stage-2 agree -> plan, click question and one zoom (no Stage-3)
        replies_2 = [
            {"choices": [{"message": {"content": '{"action":"click","x":500,"y":500,"say":"Click Export"}'}}]},
            {"choices": [{"message": {"content": "(500, 500)"}}]},  # the click question, not sure enough to skip the zoom
            {"choices": [{"message": {"content": "(500, 500)"}}]},
        ]
        calls_2: list[dict] = []

        def transport_2(url, body, headers, timeout):
            calls_2.append(body)
            return replies_2[len(calls_2) - 1]

        be2 = LocalVisionPilot(protocol="openai", model="obuntu-actor-pro", transport=transport_2)
        res2 = be2._step(sess, obs)
        self.assertEqual(len(calls_2), 3)
        self.assertAlmostEqual(res2.actions[0].x, 1280, delta=2)
        self.assertAlmostEqual(res2.actions[0].y, 720, delta=2)

        # 2. Stage-1 & Stage-2 disagree (>3% shift) -> triggers Stage-3 tight 512px refinement
        replies_3 = [
            {"choices": [{"message": {"content": '{"action":"click","x":500,"y":500,"say":"Click Export"}'}}]},
            {"choices": [{"message": {"content": "(500, 500)"}}]},  # the click question, not sure enough to skip the zoom
            {"choices": [{"message": {"content": "(800, 500)"}}]},  # shifted right inside 1024px crop
            {"choices": [{"message": {"content": "(500, 500)"}}]},  # centered inside tight 512px crop
        ]
        calls_3: list[dict] = []

        def transport_3(url, body, headers, timeout):
            calls_3.append(body)
            return replies_3[len(calls_3) - 1]

        be3 = LocalVisionPilot(protocol="openai", model="obuntu-actor-pro", transport=transport_3)
        res3 = be3._step(sess, obs)
        self.assertEqual(len(calls_3), 4)
        # Stage-2 shifted from 1280 by +307px to ~1587px; Stage-3 confirmed center
        self.assertGreater(res3.actions[0].x, 1500)


if __name__ == "__main__":
    unittest.main()
