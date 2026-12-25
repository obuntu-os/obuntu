#!/usr/bin/env python3
"""Offline tests for computer.providers.escalating (CPU-floor-first escalation)."""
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

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))

from computer import Rect, ScreenState, UIElement  # noqa: E402
from computer import pilot_loop as PL  # noqa: E402
from computer import providers as P  # noqa: E402
from computer.providers import escalating as ESC  # noqa: E402


def _scene(n_els: int) -> ScreenState:
    els = [
        UIElement(id=f"e{i}", role="push button", name=f"Btn {i}", rect=Rect(10, i * 30, 80, 24),
                  clickable=True, source="atspi")
        for i in range(n_els)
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


class _FakeHud:
    def __init__(self):
        self.extra = {}
    def update(self, **_k): pass
    def hide_for_capture(self, _h): pass
    def flash_and_clear(self, *_a, **_k): pass


class _FakeAct:
    def __init__(self):
        self.calls = []
    def click_element(self, x, y, el=None, **_k):
        self.calls.append(("click_element", getattr(el, "id", "")))
        return True, "clicked"
    def click(self, x, y, **_k):
        self.calls.append(("click", x, y))
        return True, "clicked"


class _FakeMon:
    aborted = False
    reason = ""
    def is_paused(self): return False
    def mark_ai_cursor_move(self, *_a, **_k): pass
    def sync_cursor_baseline(self): pass
    def request_pause(self, *_a, **_k): pass


class _FakeStrong(P.PilotProvider):
    id = "local-vlm"
    label = "GPU VLM"
    kind = "local"
    needs_screenshot = True
    max_image_edge = 1280

    def __init__(self):
        super().__init__(model="actor-pro")
        self.calls = 0

    def _ready(self):
        return True, "ready"

    def _step(self, session, obs):
        self.calls += 1
        if not obs.has_image:
            raise P.ProviderUnavailable("needs image")
        return P.StepResult(actions=[], done=True, message="done by GPU VLM", label="local-vlm:actor-pro")


class EscalatingProviderTests(unittest.TestCase):
    def _fake_capture(self, d: str):
        from PIL import Image  # type: ignore
        p = pathlib.Path(d) / "shot.png"
        Image.new("RGB", (1280, 720), (30, 30, 30)).save(p)
        return str(p), Rect(0, 0, 1280, 720)

    def test_rich_tree_finishes_on_cpu_without_waking_gpu_or_capturing(self):
        cpu_calls = []

        def cpu_complete(msgs, _sys, _sc):
            cpu_calls.append(msgs[0]["content"])
            if len(cpu_calls) == 1:
                return '{"action":"click","element_id":"e0","say":"Click Btn 0"}', "ollama:cpu-fast"
            return '{"action":"done","text":"finished on CPU"}', "ollama:cpu-fast"

        fast = P.TextOnlyPlanner(route_provider="ollama", model="cpu-fast", complete=cpu_complete)
        strong = _FakeStrong()
        be = ESC.EscalatingProvider(fast, strong)

        captures = []
        step_n = [0]

        def obs_changing(**_k):
            step_n[0] += 1
            st = _scene(10)
            if step_n[0] >= 2:
                # Clicking Btn 0 changed the UI tree (e.g. menu opened)
                st.elements.append(UIElement(id="e10", role="menuitem", name="Open", rect=Rect(10, 310, 80, 24),
                                             clickable=True, source="atspi"))
            return st

        pol = {"ai": {"mode": "local"}, "computer": {"ground_mode": "off"}}
        res = PL.run_native_task(
            "Click Btn 0", be, "", policy=pol, confirm_enabled=False,
            hud=_FakeHud(), actuator=_FakeAct(), monitor=_FakeMon(), steps_limit=5,
            observe_override=obs_changing,
            capture=lambda mon: (captures.append(1) or ("", Rect(0, 0, 1, 1))),
            sleep=lambda _s: None,
        )
        self.assertEqual(res["status"], "done")
        self.assertEqual(len(cpu_calls), 2)
        self.assertEqual(strong.calls, 0, "GPU VLM must never wake on rich AT-SPI task")
        self.assertEqual(captures, [], "no screenshot should be taken on rich AT-SPI task")

    def test_thin_tree_immediately_escalates_to_gpu_vlm(self):
        cpu_calls = []
        fast = P.TextOnlyPlanner(route_provider="ollama", model="cpu-fast",
                                 complete=lambda *_: (cpu_calls.append(1) or '{"action":"done"}', "ollama:cpu-fast"))
        strong = _FakeStrong()
        be = ESC.EscalatingProvider(fast, strong)

        with tempfile.TemporaryDirectory() as d:
            pol = {"ai": {"mode": "local"}, "computer": {"verify": False, "ground_mode": "off"}}
            res = PL.run_native_task(
                "Click canvas button", be, "", policy=pol, confirm_enabled=False,
                hud=_FakeHud(), actuator=_FakeAct(), monitor=_FakeMon(), steps_limit=4,
                observe_override=lambda **_k: _scene(2),
                capture=lambda _mon: self._fake_capture(d),
                sleep=lambda _s: None,
            )
        self.assertEqual(res["status"], "done")
        self.assertEqual(cpu_calls, [], "thin tree should go straight to vision")
        self.assertEqual(strong.calls, 1)

    def test_cpu_error_escalates_and_captures_screenshot_for_gpu_vlm(self):
        cpu_calls = []

        def broken_cpu(*_a):
            cpu_calls.append(1)
            return "not json at all", "ollama:cpu-fast"

        fast = P.TextOnlyPlanner(route_provider="ollama", model="cpu-fast", complete=broken_cpu)
        strong = _FakeStrong()
        be = ESC.EscalatingProvider(fast, strong)

        with tempfile.TemporaryDirectory() as d:
            pol = {"ai": {"mode": "local"}, "computer": {"verify": False, "ground_mode": "off"}}
            res = PL.run_native_task(
                "Click Btn 0", be, "", policy=pol, confirm_enabled=False,
                hud=_FakeHud(), actuator=_FakeAct(), monitor=_FakeMon(), steps_limit=5,
                observe_override=lambda **_k: _scene(10),
                capture=lambda _mon: self._fake_capture(d),
                sleep=lambda _s: None,
            )
        self.assertEqual(res["status"], "done")
        self.assertEqual(len(cpu_calls), 1)
        self.assertEqual(strong.calls, 1)

    def test_cpu_spec_and_enabled_flags(self):
        with mock.patch.dict(os.environ, {"OBUNTU_PILOT_CPU_FIRST": "", "OBUNTU_PILOT_CPU_MODEL": ""}, clear=False):
            self.assertFalse(ESC.enabled({}))
            self.assertTrue(ESC.enabled({"computer": {"cpu_first": True}}))
            self.assertEqual(ESC.cpu_spec({"computer": {"cpu_model": "local-openai:actor-lite"}}), ("local-openai", "actor-lite"))
            self.assertEqual(ESC.cpu_spec({"computer": {"cpu_model": "qwen3:1.7b"}}), ("ollama", "qwen3:1.7b"))
        with mock.patch.dict(os.environ, {"OBUNTU_PILOT_CPU_FIRST": "1", "OBUNTU_PILOT_CPU_MODEL": "ollama:qwen3:1.7b"}):
            self.assertTrue(ESC.enabled({}))
            self.assertEqual(ESC.cpu_spec({}), ("ollama", "qwen3:1.7b"))

    def test_build_local_cpu_planner_enforces_loopback_rejects_cloud_and_sets_num_gpu_zero(self):
        # Cloud-proxied Ollama tag is rejected
        self.assertIsNone(ESC.build_local_cpu_planner("ollama", "qwen3:1.7b-cloud", base_url="http://127.0.0.1:11434"))
        # Remote endpoints are unconditionally rejected
        self.assertIsNone(ESC.build_local_cpu_planner("ollama", "qwen3:1.7b", base_url="https://remote.example.com"))
        self.assertIsNone(ESC.build_local_cpu_planner("local-openai", "actor-lite", base_url="http://192.168.1.50:8081/v1"))
        # local-openai without explicit loopback CPU URL is rejected (never guesses GPU server)
        with mock.patch.dict(os.environ, {"OBUNTU_PILOT_CPU_URL": ""}, clear=False):
            self.assertIsNone(ESC.build_local_cpu_planner("local-openai", "actor-lite", policy={}))

        # Valid loopback Ollama planner explicitly passes options.num_gpu = 0
        seen_bodies = []

        def fake_tx(url, body, _hdr, _to):
            seen_bodies.append((url, body))
            return {"message": {"content": '{"action":"done","text":"ok"}'}}

        tp = ESC.build_local_cpu_planner("ollama", "qwen3:1.7b", base_url="http://127.0.0.1:11434", transport=fake_tx)
        self.assertIsNotNone(tp)
        out, lbl = tp.complete([{"role": "user", "content": "hi"}], "sys", {"type": "object"})
        self.assertIn("done", out)
        self.assertEqual(lbl, "ollama-cpu:qwen3:1.7b")
        self.assertEqual(seen_bodies[0][0], "http://127.0.0.1:11434/api/chat")
        self.assertEqual(seen_bodies[0][1]["options"]["num_gpu"], 0)
        self.assertIs(seen_bodies[0][1]["think"], False)

        # Valid loopback local-openai root URL normalizes to /v1/chat/completions and disables thinking
        seen_oai = []

        def fake_oai(url, body, _hdr, _to):
            seen_oai.append((url, body))
            return {"choices": [{"message": {"content": '{"action":"done","text":"ok"}'}}]}

        tp2 = ESC.build_local_cpu_planner("local-openai", "actor-lite", base_url="http://127.0.0.1:8081", transport=fake_oai)
        self.assertIsNotNone(tp2)
        tp2.complete([{"role": "user", "content": "hi"}], "sys", {"type": "object"})
        self.assertEqual(seen_oai[0][0], "http://127.0.0.1:8081/v1/chat/completions")
        self.assertEqual(seen_oai[0][1]["chat_template_kwargs"], {"enable_thinking": False})


if __name__ == "__main__":
    unittest.main(verbosity=1)
