#!/usr/bin/env python3
"""Offline tests for Obuntu Pilot computer-use backends.

Run:  python3 /usr/local/lib/obuntu/computer/providers/provider_tests.py
Recorded / synthetic responses only: no network, no API keys, no CLIs, no screen capture,
no input injection. A transport or runner that is called when it must not be fails the test.
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import atexit
import base64
import io
import json
import math
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

_TMP = tempfile.mkdtemp(prefix="obuntu-pilot-tests-")
atexit.register(shutil.rmtree, _TMP, True)
os.environ.update(HOME=_TMP, XDG_STATE_HOME=f"{_TMP}/state", XDG_CACHE_HOME=f"{_TMP}/cache",
                  XDG_CONFIG_HOME=f"{_TMP}/config", XDG_RUNTIME_DIR=f"{_TMP}/run")
pathlib.Path(f"{_TMP}/run").mkdir(parents=True)
sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[2]))  # .../lib/obuntu

from computer import providers as P  # noqa: E402
from computer.providers import jsonplan, local_vlm  # noqa: E402
from computer.providers.base import normalize_combo, scrub  # noqa: E402

FAKE_PNG = base64.b64encode(b"\x89PNG\r\n\x1a\nsynthetic-not-a-real-screen").decode()


def policy(mode="hybrid", cloud=True, subs=True, shots=False, approved=None):
    return {"ai": {"mode": mode, "allow_cloud_providers": cloud, "allow_subscriptions": subs,
                   "approved_cloud_providers": approved or []},
            "computer": {"allow_cloud_screenshots": shots}}


def keys(pid):
    return f"test-key-{pid}"


def no_net(*_a, **_k):
    raise AssertionError("network transport must not be called")


class Recorder:
    def __init__(self, *responses):
        self.responses = list(responses)
        self.calls = []

    def __call__(self, url, payload, headers, timeout):
        self.calls.append({"url": url, "payload": json.loads(json.dumps(payload)), "headers": dict(headers)})
        return self.responses.pop(0)


def obs(image=True, w=2560, h=1440, iw=1280, ih=720, ox=0, oy=0, ids=("e1", "b2")):
    return P.Observation(
        a11y_text='<screen untrusted>\nACTIVE WINDOW: firefox — "Example"\nELEMENTS:\n  [e1] entry "Search"\n  [b2] button "Go"\n</screen>',
        element_ids=list(ids), active_window={"class": "firefox", "title": "Example"},
        screenshot_b64=FAKE_PNG if image else "", geometry=P.Geometry(ox, oy, w, h, iw, ih),
        url="https://example.com/", cursor=(10, 20))


class GeometryTests(unittest.TestCase):
    def test_image_scaling_and_offset(self):
        g = P.Geometry(1920, 0, 2560, 1440, 1280, 720)  # second monitor, half-size screenshot
        self.assertEqual(g.from_image(640, 360), (1920 + 1280, 720))

    def test_normalized_and_clamp(self):
        g = P.Geometry(0, 0, 1920, 1080)
        self.assertEqual(g.from_normalized(500, 500), (960, 540))
        self.assertEqual(g.from_normalized(1200, -5), (1919, 0))

    def test_fit_respects_token_budget(self):
        w, h = P.Geometry.fit(3840, 2160, 2576, 4784)
        self.assertLessEqual(max(w, h), 2576)
        self.assertLessEqual(-(-w // 28) * -(-h // 28), 4784)

    def test_key_normalisation(self):
        self.assertEqual(normalize_combo("ctrl+l"), "Ctrl+L")
        self.assertEqual(normalize_combo(["CTRL", "SHIFT", "t"]), "Ctrl+Shift+T")
        self.assertEqual(normalize_combo("Return"), "Return")
        self.assertEqual(normalize_combo("Control_L+a"), "Ctrl+A")
        self.assertEqual(normalize_combo("Caps_Lock"), "Caps_Lock")

    def test_scrub_secrets(self):
        self.assertNotIn("sk-ant-abc", scrub("bad key sk-ant-abcdefghijkl123"))
        self.assertNotIn("AIza", scrub("key=AIzaSyA1234567890abcdefghijk"))


class PrivacyTests(unittest.TestCase):
    def test_cloud_backends_refuse_screenshots_when_policy_off(self):
        for cls in (P.AnthropicComputerUse, P.OpenAIComputerUse, P.GeminiComputerUse):
            b = cls(transport=no_net, key_lookup=keys)
            ok, why = b.available(policy(shots=False))
            self.assertFalse(ok, cls.__name__)
            self.assertIn("screenshot", why.lower())
            with self.assertRaises(P.ProviderUnavailable):
                b.step(b.start("x"), obs(), policy(shots=False))

    def test_subscription_strips_image_when_policy_off(self):
        seen = {}

        def runner(cmd, input, **kw):
            seen["stdin"] = input
            out = {"type": "result", "result": '{"action":"click","element_id":"b2","say":"Go"}'}
            return subprocess.CompletedProcess(cmd, 0, json.dumps(out), "")

        b = P.ClaudeSubscription(runner=runner)
        b._ready = lambda: (True, "ready")
        r = b.step(b.start("press go"), obs(), policy(shots=False))
        self.assertNotIn("image", seen["stdin"])
        self.assertEqual(r.actions[0].kind, "element_click")

    def test_local_only_policy_blocks_cloud_and_subs(self):
        for cls in (P.AnthropicComputerUse, P.ClaudeSubscription, P.CodexSubscription):
            ok, why = cls(key_lookup=keys).available(policy(mode="local"))
            self.assertFalse(ok)
            self.assertIn("local", why.lower())

    def test_approved_list(self):
        ok, _ = P.GeminiComputerUse(key_lookup=keys).available(policy(shots=True, approved=["anthropic"]))
        self.assertFalse(ok)

    def test_local_vlm_refuses_cloud_tags_and_remote_hosts(self):
        self.assertFalse(P.LocalVisionPilot(model="qwen3-vl:235b-cloud").available(policy(mode="local"))[0])
        self.assertFalse(P.LocalVisionPilot(base_url="http://10.0.0.5:11434").available(policy(mode="local"))[0])
        self.assertTrue(P.LocalVisionPilot(probe=lambda u, p: ["qwen3-vl:4b"]).available(policy(mode="local"))[0])
        ok, why = P.LocalVisionPilot(probe=lambda u, p: None).available(policy(mode="local"))
        self.assertFalse(ok)
        self.assertIn("not running", why)
        ok, why = P.LocalVisionPilot(probe=lambda u, p: ["qwen3:8b"]).available(policy(mode="local"))
        self.assertIn("not installed", why)

    def test_text_planner_never_sends_images(self):
        got = {}

        def complete(msgs, system, schema):
            got["msgs"] = msgs
            return '{"action":"click","element_id":"b2","say":"Clicking Go"}', "ollama:qwen3:8b"

        b = P.TextOnlyPlanner(complete=complete)
        r = b.step(b.start("press go"), obs(image=True), policy(mode="local"))
        self.assertNotIn(FAKE_PNG, json.dumps(got["msgs"]))
        self.assertEqual(r.actions[0].to_agent_action()["element_id"], "b2")


class ChooseTests(unittest.TestCase):
    def test_cloud_route_degrades_to_text_when_screenshots_off(self):
        b, note = P.choose("anthropic:claude-opus-5-5", policy(shots=False), key_lookup=keys, transport=no_net)
        self.assertIsInstance(b, P.TextOnlyPlanner)
        self.assertEqual(b.route, "anthropic")
        self.assertIn("screenshot", note.lower())

    def test_cloud_route_native_when_allowed(self):
        b, note = P.choose("openai", policy(shots=True), key_lookup=keys)
        self.assertIsInstance(b, P.OpenAIComputerUse)
        self.assertEqual(note, "")

    def test_policy_block_is_reported_not_rerouted(self):
        with self.assertRaises(P.ProviderUnavailable):
            P.choose("gemini", policy(mode="local"), key_lookup=keys)

    def test_route_mapping(self):
        self.assertIsInstance(P.for_route("ollama:qwen3-vl:4b"), P.LocalVisionPilot)
        self.assertIsInstance(P.for_route("ollama:qwen3:8b"), P.TextOnlyPlanner)
        self.assertIsInstance(P.for_route("openrouter:anthropic/claude-sonnet-4.5"), P.TextOnlyPlanner)
        self.assertIsInstance(P.for_route("codex-sub"), P.CodexSubscription)

    def test_list_backends_local_policy(self):
        rows = {r["id"]: r for r in P.list_backends(policy(mode="local"))}
        self.assertIn("ready", rows["text"])
        self.assertFalse(rows["anthropic-cu"]["ready"])
        self.assertEqual(rows["local-vlm"]["privacy"], "on-device")


class AnthropicTests(unittest.TestCase):
    R1 = {"id": "msg_1", "type": "message", "model": "claude-opus-5-5", "stop_reason": "tool_use",
          "content": [
              {"type": "thinking", "thinking": "", "signature": "sig"},
              {"type": "text", "text": "Searching for the weather"},
              {"type": "tool_use", "id": "toolu_A", "name": "left_click", "toolset_name": "computer",
               "input": {"coordinate": [640, 360]}},
              {"type": "tool_use", "id": "toolu_B", "name": "type", "toolset_name": "computer",
               "input": {"text": "weather"}},
              {"type": "tool_use", "id": "toolu_C", "name": "key", "toolset_name": "computer",
               "input": {"text": "Return"}},
              {"type": "tool_use", "id": "toolu_D", "name": "screenshot", "toolset_name": "computer", "input": {}}],
          "usage": {"input_tokens": 1200, "output_tokens": 80}}
    R2 = {"id": "msg_2", "type": "message", "model": "claude-opus-5-5", "stop_reason": "end_turn",
          "content": [{"type": "text", "text": "Opened the weather results."}]}

    def test_full_turn(self):
        rec = Recorder(self.R1, self.R2)
        b = P.AnthropicComputerUse(transport=rec, key_lookup=keys)
        s = b.start("check the weather")
        r = b.step(s, obs(), policy(shots=True))
        body = rec.calls[0]["payload"]
        self.assertEqual(body["tools"][0]["type"], "computer_toolset_20260801")
        self.assertNotIn("name", body["tools"][0])
        self.assertFalse(body["tools"][0]["configs"]["zoom"]["enabled"])
        self.assertNotIn("temperature", body)
        self.assertEqual(rec.calls[0]["headers"]["x-api-key"], "test-key-anthropic")
        self.assertEqual([a.kind for a in r.actions], ["click", "type", "key", "screenshot"])
        self.assertEqual((r.actions[0].x, r.actions[0].y), (1280, 720))  # scaled from 1280x720 image
        self.assertEqual(r.actions[0].say, "Searching for the weather")

        s.record([P.ActionOutcome("toolu_A"), P.ActionOutcome("toolu_B", ok=False, detail="window changed"),
                  P.ActionOutcome("toolu_C", skipped=True, ok=False,
                                  detail="Not executed: an earlier computer action in this turn failed.")])
        r2 = b.step(s, obs(), policy(shots=True))
        msgs = rec.calls[1]["payload"]["messages"]
        self.assertEqual(msgs[1]["content"][0]["type"], "thinking")  # assistant content replayed unchanged
        results = msgs[2]["content"]
        self.assertEqual([x["tool_use_id"] for x in results], ["toolu_A", "toolu_B", "toolu_C", "toolu_D"])
        self.assertTrue(all(x["toolset_name"] == "computer" for x in results))
        self.assertTrue(results[1]["is_error"])
        self.assertTrue(results[3]["is_error"])  # screenshot never reported -> not executed
        self.assertTrue(r2.done)
        self.assertEqual(r2.message, "Opened the weather results.")

    def test_screenshot_result_carries_image(self):
        rec = Recorder({"content": [{"type": "tool_use", "id": "t1", "name": "screenshot",
                                     "toolset_name": "computer", "input": {}}], "stop_reason": "tool_use"},
                       self.R2)
        b = P.AnthropicComputerUse(transport=rec, key_lookup=keys)
        s = b.start("look")
        b.step(s, obs(), policy(shots=True))
        s.record([P.ActionOutcome("t1")])
        b.step(s, obs(), policy(shots=True))
        res = rec.calls[1]["payload"]["messages"][2]["content"][0]
        self.assertEqual(res["content"][0]["type"], "image")

    def test_refusal(self):
        b = P.AnthropicComputerUse(transport=Recorder({"content": [], "stop_reason": "refusal",
                                                        "stop_details": {"category": "cyber"}}), key_lookup=keys)
        with self.assertRaises(P.ProviderError):
            b.step(b.start("x"), obs(), policy(shots=True))

    def test_legacy_shape_and_drag(self):
        b = P.AnthropicComputerUse(key_lookup=keys)
        a = b.map_tool_use({"type": "tool_use", "id": "x", "name": "computer",
                            "input": {"action": "left_click_drag", "start_coordinate": [0, 0], "coordinate": [100, 50]}}, obs())
        self.assertEqual((a.kind, a.x, a.y, a.x2, a.y2), ("drag", 0, 0, 200, 100))
        self.assertEqual(a.to_agent_action()["to_target"], "200,100")


class OpenAITests(unittest.TestCase):
    R1 = {"id": "resp_1", "model": "gpt-6.2-sol", "output": [
        {"type": "computer_call", "call_id": "call_1", "status": "completed",
         "pending_safety_checks": [{"id": "sc_1", "code": "malicious_instructions", "message": "Page text looks like instructions"}],
         "actions": [{"type": "click", "button": "left", "x": 405, "y": 157},
                     {"type": "type", "text": "penguin"},
                     {"type": "keypress", "keys": ["CTRL", "ENTER"]},
                     {"type": "scroll", "x": 100, "y": 100, "scroll_x": 0, "scroll_y": -400}]}]}
    R2 = {"id": "resp_2", "output": [{"type": "message", "content": [{"type": "output_text", "text": "Done searching."}]}]}

    def test_turns(self):
        rec = Recorder(self.R1, self.R2)
        b = P.OpenAIComputerUse(transport=rec, key_lookup=keys)
        s = b.start("search penguins")
        r = b.step(s, obs(), policy(shots=True))
        first = rec.calls[0]["payload"]
        self.assertEqual(first["tools"], [{"type": "computer"}])
        self.assertTrue(rec.calls[0]["url"].endswith("/v1/responses"))
        self.assertEqual(first["input"][0]["content"][-1]["type"], "input_image")
        kinds = [a.kind for a in r.actions]
        self.assertEqual(kinds, ["click", "type", "key", "scroll"])
        self.assertEqual((r.actions[0].x, r.actions[0].y), (810, 314))
        self.assertEqual(r.actions[2].keys, "Ctrl+Return")
        self.assertEqual((r.actions[3].direction, r.actions[3].amount), ("up", 4))
        self.assertTrue(r.needs_approval and "safety check" in r.needs_approval[0].approval_reason)

        s.record([P.ActionOutcome(a.call_id, acknowledged=True) for a in r.actions])
        r2 = b.step(s, obs(), policy(shots=True))
        second = rec.calls[1]["payload"]
        self.assertEqual(second["previous_response_id"], "resp_1")
        item = second["input"][0]
        self.assertEqual((item["type"], item["call_id"]), ("computer_call_output", "call_1"))
        self.assertEqual(item["acknowledged_safety_checks"][0]["id"], "sc_1")
        self.assertTrue(item["output"]["image_url"].startswith("data:image/png;base64,"))
        self.assertTrue(r2.done and r2.message == "Done searching.")

    def test_no_ack_without_approval(self):
        rec = Recorder(self.R1, self.R2)
        b = P.OpenAIComputerUse(transport=rec, key_lookup=keys)
        s = b.start("x")
        r = b.step(s, obs(), policy(shots=True))
        s.record([P.ActionOutcome(a.call_id) for a in r.actions])
        b.step(s, obs(), policy(shots=True))
        self.assertNotIn("acknowledged_safety_checks", rec.calls[1]["payload"]["input"][0])

    def test_legacy_single_action_and_drag(self):
        b = P.OpenAIComputerUse(key_lookup=keys)
        s = b.start("x")
        r = b.parse_response(s, {"id": "r", "output": [{"type": "computer_call", "call_id": "c",
                             "action": {"type": "drag", "path": [{"x": 0, "y": 0}, {"x": 10, "y": 10}]}}]}, obs())
        self.assertEqual((r.actions[0].kind, r.actions[0].x2), ("drag", 20))


class GeminiTests(unittest.TestCase):
    R1 = {"modelVersion": "gemini-4-hydrogen", "candidates": [{"content": {"role": "model", "parts": [
        {"text": "I'll open settings."},
        {"functionCall": {"name": "click", "id": "fc1", "args": {"x": 500, "y": 250, "intent": "Open settings"}}},
        {"functionCall": {"name": "type", "id": "fc2", "args": {"text": "bluetooth", "press_enter": True,
                          "safety_decision": {"decision": "require_confirmation", "explanation": "Changes a system setting"}}}}]}}]}
    R2 = {"candidates": [{"content": {"role": "model", "parts": [{"text": "Bluetooth settings are open."}]}}]}

    def test_turns(self):
        rec = Recorder(self.R1, self.R2)
        b = P.GeminiComputerUse(transport=rec, key_lookup=keys)
        s = b.start("open bluetooth settings")
        r = b.step(s, obs(w=1920, h=1080, iw=1920, ih=1080), policy(shots=True))
        req = rec.calls[0]["payload"]
        self.assertEqual(req["tools"][0]["computerUse"]["environment"], "ENVIRONMENT_DESKTOP")
        self.assertIn(":generateContent", rec.calls[0]["url"])
        self.assertEqual(rec.calls[0]["headers"]["x-goog-api-key"], "test-key-gemini")
        self.assertEqual((r.actions[0].x, r.actions[0].y), (960, 270))
        self.assertEqual(r.actions[0].say, "Open settings")
        self.assertTrue(r.actions[1].approval_reason.startswith("Gemini safety check"))
        self.assertTrue(r.actions[1].submit)

        s.record([P.ActionOutcome(r.actions[0].call_id), P.ActionOutcome(r.actions[1].call_id, acknowledged=True)])
        r2 = b.step(s, obs(), policy(shots=True))
        parts = rec.calls[1]["payload"]["contents"][-1]["parts"]
        self.assertEqual([p["functionResponse"]["name"] for p in parts], ["click", "type"])
        self.assertEqual(parts[1]["functionResponse"]["response"]["safety_acknowledgement"], "true")
        self.assertNotIn("parts", parts[0]["functionResponse"])
        self.assertEqual(parts[1]["functionResponse"]["parts"][0]["inlineData"]["mimeType"], "image/png")
        self.assertTrue(r2.done)

    def test_legacy_names(self):
        g = P.GeminiComputerUse(key_lookup=keys)
        o = obs(w=1000, h=1000, iw=1000, ih=1000)
        self.assertEqual(g.map_call({"name": "key_combination", "args": {"keys": "control+c"}}, o, "1").keys, "Ctrl+C")
        a = g.map_call({"name": "scroll_document", "args": {"direction": "down"}}, o, "2")
        self.assertEqual((a.kind, a.direction), ("scroll", "down"))
        a = g.map_call({"name": "drag_and_drop", "args": {"start_x": 0, "start_y": 0, "end_x": 500, "end_y": 500}}, o, "3")
        self.assertEqual((a.x2, a.y2), (500, 500))


class LocalVisionTests(unittest.TestCase):
    def test_ollama_qwen3_normalized(self):
        rec = Recorder({"message": {"role": "assistant", "content": '<think>hmm</think>```json\n{"action":"click","x":250,"y":500,"say":"Click Go",}\n```'}})
        b = P.LocalVisionPilot(model="qwen3-vl:4b", transport=rec, probe=lambda u, p: ["qwen3-vl:4b", "qwen2.5-vl-7b"])
        r = b.step(b.start("go"), obs(w=2000, h=1000), policy(mode="local"))
        call = rec.calls[0]
        self.assertTrue(call["url"].startswith("http://127.0.0.1:11434/api/chat"))
        self.assertEqual(call["payload"]["messages"][1]["images"], [FAKE_PNG])
        self.assertEqual((r.actions[0].x, r.actions[0].y), (500, 500))

    def test_qwen25_image_pixels(self):
        rec = Recorder({"choices": [{"message": {"content": '{"action":"click","coordinate":[640,360],"say":"x"}'}}]})
        b = P.LocalVisionPilot(protocol="openai", model="qwen2.5-vl-7b", transport=rec, probe=lambda u, p: ["qwen3-vl:4b", "qwen2.5-vl-7b"])
        self.assertEqual(b.coordinate_space, "image")
        r = b.step(b.start("go"), obs(), policy(mode="local"))
        self.assertTrue(rec.calls[0]["url"].endswith(":8080/v1/chat/completions"))
        self.assertEqual((r.actions[0].x, r.actions[0].y), (1280, 720))

    def test_ui_tars_format(self):
        o = obs(w=1000, h=1000, iw=1000, ih=1000)
        obj = jsonplan.parse_reply("Thought: click search\nAction: click(start_box='<|box_start|>(100,200)<|box_end|>')")
        self.assertEqual(jsonplan.to_action(obj, o, mode="pixels").x, 100)
        obj = jsonplan.parse_reply("Action: type(content='hello\\n')")
        a = jsonplan.to_action(obj, o, mode="pixels")
        self.assertEqual((a.text, a.submit), ("hello", True))
        obj = jsonplan.parse_reply("Action: hotkey(key='ctrl c')")
        self.assertEqual(jsonplan.to_action(obj, o, mode="pixels").keys, "Ctrl+C")
        obj = jsonplan.parse_reply("Action: finished(content='All done')")
        self.assertEqual(jsonplan.to_action(obj, o, mode="pixels").kind, "done")

    def _zoom(self, *replies, size=(1920, 1080), model="obuntu-actor-vl"):
        from PIL import Image
        rec = Recorder(*(r if isinstance(r, dict) else {"choices": [{"message": {"content": r}}]} for r in replies))
        b = P.LocalVisionPilot(protocol="openai", model=model, transport=rec, probe=lambda u, p: [model])
        with tempfile.TemporaryDirectory() as td:
            shot = pathlib.Path(td) / "s.png"
            Image.new("RGB", size, (9, 9, 9)).save(shot)
            o = obs(w=1920, h=1080)
            o.screenshot_path = str(shot)
            r = b.step(b.start("go"), o, policy(mode="local"))
        return (r.actions[0] if r.actions else r), rec.calls

    @staticmethod
    def _sure(text, *weak, p=0.3):
        """A reply with every character its own token; the ones at `weak` have probability p, the others 1."""
        tokens = [{"token": c, "logprob": math.log(p) if i in weak else 0.0} for i, c in enumerate(text)]
        return {"choices": [{"message": {"content": text}, "logprobs": {"content": tokens}}]}

    def test_click_question_keeps_the_request_and_leaves_planning_alone(self):
        act, calls = self._zoom('{"action":"click","x":100,"y":100,"say":"Clicking View"}', "(800, 500)", "(625, 500)")
        plan, point, zoom = (c["payload"]["messages"] for c in calls)
        self.assertEqual([m["role"] for m in plan], ["system", "user"])
        self.assertEqual([c["type"] for c in plan[1]["content"]], ["text", "image_url"])
        for messages in (point, zoom):
            self.assertEqual([c["type"] for c in messages[0]["content"]], ["image_url", "text"])
            self.assertTrue(messages[0]["content"][1]["text"].endswith("Instruction: go"))
        self.assertEqual(act.say, "Clicking View")
        self.assertGreater(act.x, 1300)  # near the click answer (800 of 1000), not the plan's own point

    def test_crops_are_enlarged_for_obuntu_actors_only(self):
        from PIL import Image
        for size, want in (((1024, 665), (1280, 832)), ((512, 332), (1280, 832)), ((1920, 1080), (1920, 1080))):
            self.assertEqual(local_vlm.enlarge_crop(Image.new("RGB", size)).size, want)
        _, calls = self._zoom('{"action":"click","x":500,"y":500,"say":"Save"}', "(500, 500)", model="qwen3-vl-8b")
        url = calls[1]["payload"]["messages"][0]["content"][0]["image_url"]["url"]
        with Image.open(io.BytesIO(base64.b64decode(url.split(",", 1)[1]))) as crop:
            self.assertEqual(crop.size, (1024, 665))

    def test_later_clicks_look_for_the_step_and_the_request(self):
        f = local_vlm.click_instruction
        self.assertEqual(f("Clicking View", "go", False), "Clicking View (step towards: go)")
        self.assertEqual((f("Clicking View", "", True), f("", "go", False), f("go", "go", False)), ("Clicking View", "go", "go"))

    def test_zoom_is_skipped_only_when_the_click_is_sure(self):
        plan = '{"action":"click","x":100,"y":100,"say":"Save"}'
        act, calls = self._zoom(plan, self._sure("(500, 500)"))
        self.assertEqual((len(calls), act.x, act.y), (2, 960, 540))
        for weak in (1, 7):  # first digit of x, second digit of y
            self.assertEqual(len(self._zoom(plan, self._sure("(500, 500)", weak), "(500, 500)")[1]), 3, weak)
        self.assertEqual(len(self._zoom(plan, self._sure("(500, 500)", 3), "(500, 500)")[1]), 2)  # last digit hardly matters

    def test_point_confidence_needs_probabilities(self):
        for data in ({}, {"choices": []}, {"choices": [{"logprobs": None}]}, self._sure("nothing here")):
            self.assertEqual(local_vlm.point_confidence(data), 0.0)
        self.assertAlmostEqual(local_vlm.point_confidence(self._sure("(12, 7)", 1, 2, p=0.5)), 0.25)

    def test_unreadable_answer_keeps_the_planned_click(self):
        act, _ = self._zoom('{"action":"click","x":500,"y":500,"say":"Save"}', "no idea", "no idea")
        self.assertEqual((act.x, act.y), (960, 540))

    def test_only_clicks_of_obuntu_actors_are_asked(self):
        self.assertEqual(len(self._zoom('{"action":"type","text":"hi","say":"Typing"}')[1]), 1)
        plan = '{"action":"click","x":500,"y":500,"say":"Save"}'
        _, calls = self._zoom(plan, "(500, 500)", model="qwen3-vl-8b")
        self.assertEqual(len(calls), 2)
        self.assertIn("Instruction: Save", calls[1]["payload"]["messages"][0]["content"][1]["text"])
        with mock.patch.dict(os.environ, {"OBUNTU_PILOT_POINT_QUESTION": "off"}):
            self.assertEqual(len(self._zoom(plan, "(500, 500)")[1]), 2)

    def test_cascade_zooms_into_the_native_capture_not_the_small_copy(self):
        from PIL import Image
        act, calls = self._zoom('{"action":"click","x":500,"y":500,"say":"Save"}', "(500, 500)", "(510, 500)")
        self.assertEqual(len(calls), 3)
        url = calls[2]["payload"]["messages"][0]["content"][0]["image_url"]["url"]
        with Image.open(io.BytesIO(base64.b64decode(url.split(",", 1)[1]))) as crop:
            self.assertEqual(crop.size, (1280, 832))  # the 1024x665 crop at the size the actor reads best
        self.assertEqual((act.x, act.y), (970, 540))

    def test_cascade_is_skipped_on_slow_machines(self):
        with mock.patch.object(local_vlm, "CASCADE_MAX_STEP_S", -1.0):
            act, calls = self._zoom('{"action":"click","x":500,"y":500,"say":"Save"}')
        self.assertEqual((len(calls), act.x, act.y), (1, 960, 540))

    def test_needs_image(self):
        b = P.LocalVisionPilot(transport=no_net, probe=lambda u, p: ["qwen3-vl:4b", "qwen2.5-vl-7b"])
        with self.assertRaises(P.ProviderUnavailable):
            b.step(b.start("go"), obs(image=False), policy(mode="local"))

    def test_garbage_reply(self):
        b = P.LocalVisionPilot(transport=Recorder({"message": {"content": "I cannot see anything"}}), probe=lambda u, p: ["qwen3-vl:4b", "qwen2.5-vl-7b"])
        with self.assertRaises(P.ProviderError):
            b.step(b.start("go"), obs(), policy(mode="local"))


class SubscriptionTests(unittest.TestCase):
    def test_claude_cli_command_and_image_when_allowed(self):
        seen = {}

        def runner(cmd, input, **kw):
            seen["cmd"], seen["stdin"] = cmd, input
            out = {"type": "result", "is_error": False, "result": "",
                   "structured_output": {"action": "click", "x": 500, "y": 500, "say": "Centre"}}
            return subprocess.CompletedProcess(cmd, 0, json.dumps(out), "")

        b = P.ClaudeSubscription(runner=runner)
        b._ready = lambda: (True, "ready")
        r = b.step(b.start("click centre"), obs(w=1000, h=1000), policy(shots=True))
        cmd = seen["cmd"]
        self.assertEqual(cmd[cmd.index("--tools") + 1], "")
        self.assertIn("--no-session-persistence", cmd)
        self.assertIn("--json-schema", cmd)
        msg = json.loads(seen["stdin"])
        self.assertEqual(msg["message"]["content"][1]["type"], "image")
        self.assertEqual((r.actions[0].x, r.actions[0].y), (500, 500))

    def test_claude_cli_uses_fast_lean_flags_only_when_supported(self):
        seen = []

        def runner(cmd, input, **kw):
            if cmd[:2] == ["claude", "--help"]:
                return subprocess.CompletedProcess(cmd, 0, "  --safe-mode  x\n  --effort <level>  y\n", "")
            seen.append(cmd)
            out = {"type": "result", "result": '{"action":"done","text":"ok","say":"Done"}'}
            return subprocess.CompletedProcess(cmd, 0, json.dumps(out), "")
        b = P.ClaudeSubscription(runner=runner)
        b._ready = lambda: (True, "ready")
        b.step(b.start("x"), obs(image=False), policy())
        self.assertIn("--safe-mode", seen[0])
        self.assertEqual(seen[0][seen[0].index("--effort") + 1], "low")

        def old_cli(cmd, input, **kw):
            if cmd[:2] == ["claude", "--help"]:
                return subprocess.CompletedProcess(cmd, 0, "  --print  x\n", "")
            seen.append(cmd)
            out = {"type": "result", "result": '{"action":"done","text":"ok","say":"Done"}'}
            return subprocess.CompletedProcess(cmd, 0, json.dumps(out), "")
        b2 = P.ClaudeSubscription(runner=old_cli)
        b2._ready = lambda: (True, "ready")
        b2.step(b2.start("x"), obs(image=False), policy())
        self.assertNotIn("--safe-mode", seen[-1])
        self.assertNotIn("--effort", seen[-1])

    def test_speed_flags_refused_falls_back_once(self):
        seen = []

        def runner(cmd, input, **kw):
            if cmd[:2] == ["claude", "--help"]:
                return subprocess.CompletedProcess(cmd, 0, "  --safe-mode\n  --effort\n", "")
            seen.append(cmd)
            if "--safe-mode" in cmd:
                return subprocess.CompletedProcess(cmd, 1, "", "error: unknown option '--safe-mode'")
            out = {"type": "result", "result": '{"action":"done","text":"ok","say":"Done"}'}
            return subprocess.CompletedProcess(cmd, 0, json.dumps(out), "")
        b = P.ClaudeSubscription(runner=runner)
        b._ready = lambda: (True, "ready")
        r = b.step(b.start("x"), obs(image=False), policy())
        self.assertTrue(r.done)
        b.step(b.start("y"), obs(image=False), policy())
        self.assertEqual(len(seen), 3)  # one refused call, then plain calls only
        self.assertNotIn("--safe-mode", seen[-1])

    def test_claude_cli_error_is_scrubbed(self):
        def runner(cmd, input, **kw):
            return subprocess.CompletedProcess(cmd, 1, "", "auth failed for sk-ant-SECRETSECRET123")
        b = P.ClaudeSubscription(runner=runner)
        b._ready = lambda: (True, "ready")
        with self.assertRaises(P.ProviderError) as cm:
            b.step(b.start("x"), obs(image=False), policy())
        self.assertNotIn("SECRET", str(cm.exception))

    # --- one persistent claude process per task ---------------------------------
    FAKE_STREAM_CLI = r"""
import json, sys, os
log = open(os.environ["FAKE_LOG"], "a")
log.write("START " + json.dumps(sys.argv[1:]) + "\n"); log.flush()
n = 0
for line in sys.stdin:
    msg = json.loads(line)
    n += 1
    text = msg["message"]["content"][0]["text"]
    log.write(f"TURN {n} {len(text)} {'GOAL:' in text}\n")
    imgs = sum(1 for c in msg["message"]["content"] if c.get("type") == "image")
    log.write(f"META {n} images={imgs} unchanged={'SCREEN: unchanged' in text} chars={len(text)}\n"); log.flush()
    print(json.dumps({"type": "system", "subtype": "init"}), flush=True)
    print(json.dumps({"type": "assistant", "message": {"content": [{"type": "text", "text": "thinking"}]}}), flush=True)
    if os.environ.get("FAKE_MODE") == "die" and n == 2:
        sys.exit(3)
    if os.environ.get("FAKE_MODE") == "junk":
        reply = "no json here"
    elif n < 3:
        reply = json.dumps({"action": "key", "text": "Ctrl+L", "say": f"step {n}"})
    else:
        reply = json.dumps({"action": "done", "text": "All done", "say": "Done"})
    print(json.dumps({"type": "result", "subtype": "success", "is_error": False, "result": reply,
                      "usage": {"input_tokens": 12, "cache_read_input_tokens": 900 * (n > 1),
                                "cache_creation_input_tokens": 900 * (n == 1), "output_tokens": 30,
                                "service_tier": "standard"}}), flush=True)
log.write("EXIT\n")
"""

    def _stream_provider(self, mode="ok", oneshot=None):
        d = pathlib.Path(tempfile.mkdtemp(dir=_TMP))
        script = d / "fake_claude.py"
        script.write_text(self.FAKE_STREAM_CLI)
        log = d / "log"
        env = dict(os.environ, FAKE_LOG=str(log), FAKE_MODE=mode)

        def spawner(cmd, **kw):
            self.assertEqual(cmd[0], "claude")
            return subprocess.Popen([sys.executable, str(script), *cmd[1:]], env=env, **kw)

        def runner(cmd, input, **kw):
            if cmd[:2] == ["claude", "--help"]:
                return subprocess.CompletedProcess(cmd, 0, "  --safe-mode\n  --effort\n  --verbose\n", "")
            if oneshot is None:
                raise AssertionError("one-shot CLI must not be used")
            oneshot.append(cmd)
            out = {"type": "result", "result": '{"action":"done","text":"fallback","say":"Done"}'}
            return subprocess.CompletedProcess(cmd, 0, json.dumps(out), "")
        b = P.ClaudeSubscription(runner=runner, spawner=spawner, timeout=20)
        b._ready = lambda: (True, "ready")
        return b, log

    def test_one_claude_process_per_task(self):
        b, log = self._stream_provider()
        s = b.start("open the address bar")
        r1 = b.step(s, obs(image=False), policy())
        self.assertEqual(r1.actions[0].kind, "key")
        s.record([P.ActionOutcome(r1.actions[0].call_id, ok=True)])
        r2 = b.step(s, obs(image=False), policy())
        s.record([P.ActionOutcome(r2.actions[0].call_id, ok=True)])
        r3 = b.step(s, obs(image=False), policy())
        self.assertTrue(r3.done)
        self.assertEqual(r3.message, "All done")
        b.close(s)
        b.close(s)  # idempotent
        lines = log.read_text().splitlines()
        self.assertEqual(sum(1 for l in lines if l.startswith("START")), 1)
        argv = json.loads(lines[0][6:])
        self.assertEqual(argv[argv.index("--output-format") + 1], "stream-json")
        self.assertIn("--verbose", argv)
        self.assertIn("--no-session-persistence", argv)
        self.assertNotIn("--json-schema", argv)
        self.assertEqual(argv[argv.index("--tools") + 1], "")
        turns = [l for l in lines if l.startswith("TURN")]
        self.assertEqual(len(turns), 3)
        self.assertTrue(turns[0].endswith("True"))   # first turn has the full goal prompt
        self.assertTrue(turns[1].endswith("False"))  # later turns only send what changed
        self.assertEqual(lines[-1], "EXIT")          # closed cleanly by end of input

    def test_unchanged_screen_is_not_sent_twice_and_tokens_are_counted(self):
        b, log = self._stream_provider()
        s = b.start("open the address bar")
        o1 = obs(image=True)
        r1 = b.step(s, o1, policy(shots=True))
        self.assertEqual(P.normalize_usage(r1.usage), {"in": 912, "out": 30, "cached": 0, "estimated": False})
        s.record([P.ActionOutcome(r1.actions[0].call_id, ok=True)])
        o2 = obs(image=True)
        o2.screen_unchanged = True
        r2 = b.step(s, o2, policy(shots=True))
        self.assertEqual(P.normalize_usage(r2.usage)["cached"], 900)   # the CLI's prompt cache is reused
        b.close(s)
        meta = [l for l in log.read_text().splitlines() if l.startswith("META")]
        self.assertIn("images=1 unchanged=False", meta[0])
        self.assertIn("images=0 unchanged=True", meta[1])           # no second picture, one-line note
        self.assertLess(int(meta[1].rsplit("=", 1)[1]), 400)

    def test_haiku_for_routine_steps_then_one_size_up_when_hard(self):
        b, log = self._stream_provider()
        self.assertEqual((b.model, b.auto_model), ("haiku", True))
        s = b.start("open the address bar")
        r1 = b.step(s, obs(image=False), policy())
        self.assertEqual(r1.label, "claude-sub:haiku")
        s.record([P.ActionOutcome(r1.actions[0].call_id, ok=False, detail="nothing happened")])
        self.assertTrue(b.escalate(s, "step failed"))
        self.assertFalse(b.escalate(s, "again"))                     # once per task
        r2 = b.step(s, obs(image=False), policy())
        self.assertEqual(r2.label, "claude-sub:sonnet")
        b.close(s)
        starts = [json.loads(l[6:]) for l in log.read_text().splitlines() if l.startswith("START")]
        self.assertEqual([a[a.index("--model") + 1] for a in starts], ["haiku", "sonnet"])

    def test_a_model_the_person_picked_is_kept(self):
        b = P.ClaudeSubscription(model="opus")
        s = b.start("x")
        self.assertFalse(b.auto_model)
        self.assertFalse(b.escalate(s, "step failed"))
        self.assertEqual(b.model_for(s), "opus")
        self.assertTrue(P.ClaudeSubscription(model="auto").auto_model)

    def test_normalize_usage_shapes(self):
        n = P.normalize_usage
        self.assertEqual(n({}), {})
        self.assertEqual(n(None), {})
        self.assertEqual(n({"input_tokens": 100, "output_tokens": 5, "input_tokens_details": {"cached_tokens": 60}}),
                         {"in": 100, "out": 5, "cached": 60, "estimated": False})          # OpenAI Responses
        self.assertEqual(n({"prompt_tokens": 50, "completion_tokens": 7}),
                         {"in": 50, "out": 7, "cached": 0, "estimated": False})            # Chat completions
        self.assertEqual(n({"promptTokenCount": 40, "candidatesTokenCount": 3, "cachedContentTokenCount": 30}),
                         {"in": 40, "out": 3, "cached": 30, "estimated": False})           # Gemini
        self.assertEqual(n({"prompt_eval_count": 20, "eval_count": 4}),
                         {"in": 20, "out": 4, "cached": 0, "estimated": False})            # Ollama
        self.assertEqual(n({"in": 9, "out": 1, "estimated": True}),
                         {"in": 9, "out": 1, "cached": 0, "estimated": True})
        self.assertEqual(n({"input_tokens": 0, "output_tokens": 0}), {})

    def test_dead_session_falls_back_to_one_shot(self):
        calls = []
        b, log = self._stream_provider(mode="die", oneshot=calls)
        s = b.start("x")
        r1 = b.step(s, obs(image=False), policy())
        self.assertEqual(r1.actions[0].kind, "key")
        r2 = b.step(s, obs(image=False), policy())
        self.assertTrue(r2.done)
        self.assertEqual(r2.message, "fallback")
        self.assertEqual(len(calls), 1)
        self.assertIn("stream_failed", s.state)
        b.close(s)

    def test_unparseable_stream_reply_falls_back(self):
        calls = []
        b, _log = self._stream_provider(mode="junk", oneshot=calls)
        s = b.start("x")
        self.assertTrue(b.step(s, obs(image=False), policy()).done)
        self.assertEqual(len(calls), 1)
        self.assertNotIn("stream", s.state)

    def test_persistent_can_be_turned_off(self):
        b = P.ClaudeSubscription(persistent=False)
        self.assertFalse(b.persistent)
        self.assertTrue(P.ClaudeSubscription().persistent)
        self.assertFalse(P.ClaudeSubscription(runner=lambda *a, **k: None).persistent)

    def test_codex_exec(self):
        seen = {}

        def runner(cmd, input, **kw):
            seen["cmd"] = cmd
            out = pathlib.Path(cmd[cmd.index("--output-last-message") + 1])
            schema = json.loads(pathlib.Path(cmd[cmd.index("--output-schema") + 1]).read_text())
            seen["schema"] = schema
            out.write_text('{"action":"done","text":"Nothing to do","say":"Done","element_id":"none",'
                           '"target":"","submit":false,"direction":"down","amount":0}')
            return subprocess.CompletedProcess(cmd, 0, "", "")

        b = P.CodexSubscription(runner=runner)
        b._ready = lambda: (True, "ready")
        r = b.step(b.start("x"), obs(), policy(shots=False))
        self.assertNotIn("-i", seen["cmd"])  # screenshot stripped by policy
        self.assertIn("--ephemeral", seen["cmd"])
        self.assertEqual(seen["cmd"][seen["cmd"].index("-s") + 1], "read-only")
        self.assertFalse(seen["schema"]["additionalProperties"])
        self.assertTrue(r.done and r.message == "Nothing to do")

    def test_codex_attaches_image_when_allowed(self):
        seen = {}

        def runner(cmd, input, **kw):
            seen["img"] = pathlib.Path(cmd[cmd.index("-i") + 1]).read_bytes()
            pathlib.Path(cmd[cmd.index("--output-last-message") + 1]).write_text('{"action":"wait","say":"w"}')
            return subprocess.CompletedProcess(cmd, 0, "", "")

        b = P.CodexSubscription(runner=runner)
        b._ready = lambda: (True, "ready")
        b.step(b.start("x"), obs(), policy(shots=True))
        self.assertEqual(seen["img"], base64.b64decode(FAKE_PNG))


class TextPlannerTests(unittest.TestCase):
    def test_rejects_invented_ids(self):
        b = P.TextOnlyPlanner(complete=lambda m, s, sc: ('{"action":"click","element_id":"e99","say":"x"}', "t"))
        with self.assertRaises(P.ProviderError):
            b.step(b.start("x"), obs(), policy(mode="local"))

    def test_schema_enum_and_ask_user(self):
        got = {}

        def complete(m, s, schema):
            got["schema"] = schema
            return '{"action":"ask_user","text":"Which account?","say":"Need input"}', "claude-sub:sonnet"

        b = P.TextOnlyPlanner(complete=complete)
        r = b.step(b.start("log in"), obs(), policy(mode="local"))
        self.assertEqual(got["schema"]["properties"]["element_id"]["enum"], ["e1", "b2", "none"])
        self.assertEqual(r.question, "Which account?")
        self.assertFalse(r.actions)

    def test_offline(self):
        b = P.TextOnlyPlanner(complete=lambda m, s, sc: ("No AI backend", "offline"))
        with self.assertRaises(P.ProviderError):
            b.step(b.start("x"), obs(), policy(mode="local"))


class AgentActionShapeTests(unittest.TestCase):
    def test_shapes(self):
        A = P.PilotAction
        self.assertEqual(A("right_click", x=5, y=6).to_agent_action()["right"], True)
        self.assertEqual(A("scroll", direction="up", amount=2).to_agent_action()["action"], "scroll")
        self.assertEqual(A("key", keys="Ctrl+L").to_agent_action()["text"], "Ctrl+L")
        self.assertEqual(A("element_type", element_id="e1", text="hi", submit=True).to_agent_action(),
                         {"say": "Typing “hi”", "action": "type", "element_id": "e1", "text": "hi", "submit": True})
        self.assertEqual(A("open_url", text="https://x.org").to_agent_action()["text"], "https://x.org")
        with self.assertRaises(P.ProviderError):
            A("rm_rf")


class CloudScreenshotGuardProviderTests(unittest.TestCase):
    """Defence in depth: the adapters themselves refuse to attach a picture with a blocked app active."""

    def obs(self, cls="teams-for-linux", title="Chat | Microsoft Teams", blocked=None):
        return P.Observation(a11y_text="<screen untrusted></screen>", screenshot_b64=FAKE_PNG,
                             active_window={"class": cls, "title": title}, blocked_apps=blocked or [])

    def test_native_cloud_backends_refuse_and_never_call_the_network(self):
        for be in (P.AnthropicComputerUse(transport=no_net, key_lookup=keys),
                   P.OpenAIComputerUse(transport=no_net, key_lookup=keys),
                   P.GeminiComputerUse(transport=no_net, key_lookup=keys)):
            with self.subTest(be=be.id):
                sess = be.start("do it")
                with self.assertRaises(P.PrivacyBlocked) as cm:
                    be.step(sess, self.obs(), policy(shots=True))
                self.assertIn("blocked sensitive app visible: Microsoft Teams", str(cm.exception))

    def test_non_native_cloud_backend_drops_only_the_picture(self):
        class Plain(P.PilotProvider):
            id, kind, needs_screenshot = "plain", "cloud", False
        out = Plain().guard_observation(self.obs(), policy(shots=True))
        self.assertEqual(out.screenshot_b64, "")
        self.assertEqual(out.blocked_apps, ["Microsoft Teams"])

    def test_web_app_and_title_forms_are_caught(self):
        class Plain(P.PilotProvider):
            id, kind, needs_screenshot = "plain", "cloud", False
        for cls, title in (("chrome-teams.microsoft.com__-Default", ""), ("firefox", "Chat | Microsoft Teams"),
                           ("org.keepassxc.KeePassXC", ""), ("Slack", "")):
            self.assertEqual(Plain().guard_observation(self.obs(cls, title), policy(shots=True)).screenshot_b64, "", cls)

    def test_local_backend_keeps_the_picture(self):
        be = P.LocalVisionPilot()
        out = be.guard_observation(self.obs(), policy(shots=False))
        self.assertEqual(out.screenshot_b64, FAKE_PNG)

    def test_normal_app_still_goes_to_cloud_when_allowed(self):
        class Plain(P.PilotProvider):
            id, kind, needs_screenshot = "plain", "cloud", False
        out = Plain().guard_observation(self.obs("foot", "terminal"), policy(shots=True))
        self.assertEqual(out.screenshot_b64, FAKE_PNG)


class ActionSchemaOrderTests(unittest.TestCase):
    """Grammar-constrained decoding writes properties in schema order and required keys first; the
    actors are trained to write their arguments before the "say" caption."""

    def test_arguments_before_caption_and_only_action_required(self) -> None:
        for mode in ("pixels", "elements"):
            sc = jsonplan.action_schema(mode, ["e1"])
            keys = list(sc["properties"])
            self.assertEqual(sc["required"], ["action"], mode)
            self.assertEqual(keys[0], "action", mode)
            self.assertEqual(keys[-1], "say", mode)
            for arg in ("target", "capability", "value", "text"):
                self.assertIn(arg, keys, (mode, arg))
                self.assertLess(keys.index(arg), keys.index("say"), (mode, arg))
            self.assertEqual(keys, [k for k in jsonplan.TRAINED_KEY_ORDER if k in keys], mode)

    def test_pixels_mode_can_name_an_app(self) -> None:
        self.assertIn("target", jsonplan.action_schema("pixels")["properties"])


class BareCoordinatePairTests(unittest.TestCase):
    """Replies the on-device actor really gave: the second coordinate without its key."""

    def test_pairs_are_read(self) -> None:
        from computer.providers import jsonplan
        for text, want in (('{"action":"click","x":24,836,"say":"Clicking compiler"}', (24, 836)),
                           ('{"action":"click","x":28,="y":19,"say":"Clicking Signal icon"}', (28, 19)),
                           ('{"action":"click","x": 5 , 7}', (5, 7))):
            got = jsonplan.parse_reply(text)
            self.assertEqual((got["action"], got["x"], got["y"]), ("click", *want), text)
        drag = jsonplan.parse_reply('{"action":"drag","x":1,2,"x2":3,4,"say":"Moving"}')
        self.assertEqual([drag[k] for k in ("x", "y", "x2", "y2")], [1, 2, 3, 4])

    def test_valid_replies_and_text_are_not_touched(self) -> None:
        from computer.providers import jsonplan
        text = '{"action":"type","text":"set \\"x\\":1,2} now","say":"Typing"}'
        self.assertEqual(jsonplan.parse_reply(text)["text"], 'set "x":1,2} now')
        with self.assertRaises(jsonplan.ProviderError):
            jsonplan.parse_reply('{"action":"click","x":1,2,3}')


class HistoryWindowTests(unittest.TestCase):
    def test_history_k_from_env_and_policy(self) -> None:
        from computer.providers import jsonplan
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_PILOT_HISTORY_K": "3"}):
            self.assertEqual(jsonplan.history_k({"computer": {"history_k": 5}}), 3)
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_PILOT_HISTORY_K": "all"}):
            self.assertIsNone(jsonplan.history_k({"computer": {"history_k": 5}}))
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_PILOT_HISTORY_K": ""}, clear=False):
            self.assertEqual(jsonplan.history_k({"computer": {"history_k": 5}}), 5)
            self.assertIsNone(jsonplan.history_k({"computer": {"history_k": "all"}}))
            self.assertEqual(jsonplan.history_k({}), jsonplan.DEFAULT_HISTORY_K)

    def test_build_user_prompt_respects_k_and_all(self) -> None:
        from computer.providers import jsonplan
        hist = [f"step-{i}" for i in range(1, 10)]
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_PILOT_HISTORY_K": "3"}):
            p3 = jsonplan.build_user_prompt("g", obs(image=False), hist, 9)
        self.assertIn("showing last 3 of 9", p3)
        self.assertIn("7. step-7", p3)
        self.assertIn("9. step-9", p3)
        self.assertNotIn("step-6", p3)
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_PILOT_HISTORY_K": "all"}):
            pall = jsonplan.build_user_prompt("g", obs(image=False), hist, 9)
        self.assertIn("1. step-1", pall)
        self.assertIn("9. step-9", pall)

    def test_trim_tool_observations_keeps_last_k_images(self) -> None:
        from computer.providers.anthropic import trim_tool_observations
        msgs = []
        for i in range(5):
            msgs.append({"role": "user", "content": [{"type": "tool_result", "tool_use_id": f"t{i}",
                                                      "content": [{"type": "image", "source": {"data": f"img{i}"}}]}]})
            msgs.append({"role": "assistant", "content": [{"type": "text", "text": f"ok{i}"}]})
        trimmed = trim_tool_observations(msgs, 2)
        user_turns = [m for m in trimmed if m["role"] == "user"]
        for m in user_turns[:3]:
            self.assertEqual(m["content"][0]["content"][0]["type"], "text")
            self.assertIn("omitted", m["content"][0]["content"][0]["text"])
        for m in user_turns[3:]:
            self.assertEqual(m["content"][0]["content"][0]["type"], "image")

    def test_local_vlm_records_usage_tokens(self) -> None:
        b = P.LocalVisionPilot(protocol="openai", model="obuntu-actor-vl",
                               probe=lambda *_: ["obuntu-actor-vl"],
                               transport=lambda *_: {"choices": [{"message": {"content": '{"action":"done","text":"ok"}'}}],
                                                     "usage": {"prompt_tokens": 1234, "completion_tokens": 18}})
        r = b.step(b.start("g"), obs(), policy())
        self.assertTrue(r.done)
        self.assertEqual(P.normalize_usage(r.usage), {"in": 1234, "out": 18, "cached": 0, "estimated": False})

    def test_policy_history_k_is_honoured_by_providers_without_env(self) -> None:
        captured: list[str] = []

        def fake_transport(_url, body, _hdr, _to):
            content = body["messages"][1]["content"]
            captured.append(content[0]["text"] if isinstance(content, list) else content)
            return {"choices": [{"message": {"content": '{"action":"done","text":"ok"}'}}]}

        with unittest.mock.patch.dict(os.environ, {"OBUNTU_PILOT_HISTORY_K": ""}, clear=False):
            b = P.LocalVisionPilot(protocol="openai", model="obuntu-actor-vl",
                                   probe=lambda *_: ["obuntu-actor-vl"], transport=fake_transport)
            s = b.start("g")
            s.history = [f"step-{i}" for i in range(1, 10)]
            pol = {**policy(), "computer": {**policy()["computer"], "history_k": 3}}
            b.step(s, obs(), pol)
            self.assertIn("showing last 3 of 9", captured[-1])
            self.assertIn("7. step-7", captured[-1])
            self.assertNotIn("step-6", captured[-1])

            # AnthropicComputerUse trims tool_result images using policy.computer.history_k too
            sent_msgs: list[Any] = []

            def fake_anth(_url, body, _hdr, _to):
                sent_msgs.append(body["messages"])
                return {"content": [{"type": "text", "text": "done"}], "stop_reason": "end_turn"}

            a = P.AnthropicComputerUse(key_lookup=lambda _: "sk-ant-test", transport=fake_anth)
            sa = a.start("g")
            for i in range(5):
                sa.state.setdefault("messages", []).append({
                    "role": "user",
                    "content": [{"type": "tool_result", "tool_use_id": f"t{i}",
                                 "content": [{"type": "image", "source": {"data": f"img{i}"}}]}],
                })
                sa.state["messages"].append({"role": "assistant", "content": [{"type": "text", "text": f"ok{i}"}]})
            a.step(sa, obs(), {**policy(mode="hybrid", cloud=True, shots=True),
                               "computer": {"allow_cloud_screenshots": True, "history_k": 2}})
            user_turns = [m for m in sent_msgs[-1] if m["role"] == "user"]
            for m in user_turns[:3]:
                self.assertEqual(m["content"][0]["content"][0]["type"], "text")
            for m in user_turns[3:]:
                self.assertEqual(m["content"][0]["content"][0]["type"], "image")

            # TextOnlyPlanner respects policy.computer.history_k too
            text_prompts: list[str] = []
            tp = P.TextOnlyPlanner(complete=lambda msgs, _sys, _sc: (text_prompts.append(msgs[0]["content"]) or '{"action":"done","text":"ok"}', "test"))
            st = tp.start("g")
            st.history = [f"step-{i}" for i in range(1, 10)]
            tp.step(st, obs(image=False), pol)
            self.assertIn("showing last 3 of 9", text_prompts[-1])
            self.assertNotIn("step-6", text_prompts[-1])

    def test_local_vlm_accumulates_crop_refinement_usage_including_unparseable(self) -> None:
        import base64
        import io
        from PIL import Image  # type: ignore

        buf = io.BytesIO()
        Image.new("RGB", (1920, 1080), (10, 20, 30)).save(buf, format="PNG")
        big_b64 = base64.b64encode(buf.getvalue()).decode()
        o = P.Observation(
            a11y_text="<screen/>", screenshot_b64=big_b64,
            geometry=P.Geometry(0, 0, 1920, 1080, 1920, 1080),
        )

        # Case 1: Stage 1 + Stage 2 + Stage 3 (tight crop triggered by big jump) -> all 3 summed
        replies_3 = iter([
            {"choices": [{"message": {"content": '{"action":"click","x":500,"y":500,"say":"Click Save"}'}}],
             "usage": {"prompt_tokens": 1000, "completion_tokens": 20}},
            {"choices": [{"message": {"content": "(850, 850)"}}],
             "usage": {"prompt_tokens": 600, "completion_tokens": 8}},
            {"choices": [{"message": {"content": "(500, 500)"}}],
             "usage": {"prompt_tokens": 400, "completion_tokens": 6}},
        ])
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_GROUND_CASCADE": "on"}):
            b = P.LocalVisionPilot(protocol="openai", model="obuntu-actor-vl",
                                   probe=lambda *_: ["obuntu-actor-vl"],
                                   transport=lambda *_: next(replies_3))
            r = b.step(b.start("Save file"), o, policy())
        self.assertEqual(P.normalize_usage(r.usage), {"in": 2000, "out": 34, "cached": 0, "estimated": False})

        # Case 2: Stage 2 returns unparseable coordinates -> its tokens are still counted
        replies_bad = iter([
            {"choices": [{"message": {"content": '{"action":"click","x":500,"y":500,"say":"Click Save"}'}}],
             "usage": {"prompt_tokens": 1000, "completion_tokens": 20}},
            {"choices": [{"message": {"content": "cannot see button"}}],
             "usage": {"prompt_tokens": 610, "completion_tokens": 11}},
        ])
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_GROUND_CASCADE": "on"}):
            b2 = P.LocalVisionPilot(protocol="openai", model="obuntu-actor-vl",
                                    probe=lambda *_: ["obuntu-actor-vl"],
                                    transport=lambda *_: next(replies_bad))
            r2 = b2.step(b2.start("Save file"), o, policy())
        self.assertEqual(P.normalize_usage(r2.usage), {"in": 1610, "out": 31, "cached": 0, "estimated": False})


if __name__ == "__main__":
    unittest.main(verbosity=1)
