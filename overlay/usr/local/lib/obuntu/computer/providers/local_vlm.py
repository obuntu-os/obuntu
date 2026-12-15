"""
Local vision-language models: Ollama (`/api/chat`) or any loopback OpenAI-compatible server
(llama.cpp `llama-server`, vLLM, LM Studio) serving Qwen3-VL, Qwen2.5-VL, UI-TARS, Gemma 3, etc.

Screenshots never leave the machine: the endpoint must be loopback and Ollama `*-cloud` tags are
refused. The model plans one action per turn (jsonplan). Coordinate conventions differ by family:
  * Qwen3-VL, UI-TARS v1, Gemini-style prompts: 0..1000 grid   -> "normalized"
  * Qwen2.5-VL, UI-TARS-1.5 / 2: pixels of the image we sent    -> "image"
"""
from __future__ import annotations

import re
from typing import Any

from . import jsonplan
from .anthropic import _single
from .base import (
    Observation,
    PilotProvider,
    ProviderError,
    ProviderUnavailable,
    Session,
    StepResult,
    is_loopback_url,
)

_CLOUD_TAG = re.compile(r"(?:^|[-:/.])cloud(?:$|[:/.-])", re.I)
IMAGE_PIXEL_FAMILIES = ("qwen2.5-vl", "qwen2.5vl", "ui-tars-1.5", "ui-tars-2", "uitars-1.5")


def coordinate_mode(model: str) -> str:
    m = (model or "").lower()
    return "image" if any(f in m for f in IMAGE_PIXEL_FAMILIES) else "normalized"


class LocalVisionPilot(PilotProvider):
    id = "local-vlm"
    label = "Local vision model (Ollama / llama.cpp)"
    kind = "local"
    route_provider = "ollama"
    native = False
    needs_screenshot = True
    coordinate_space = "normalized"
    default_model = "qwen3-vl:4b"
    max_image_edge = 1280

    def __init__(self, *, protocol: str = "ollama", **kw: Any) -> None:
        super().__init__(**kw)
        self.protocol = protocol  # ollama | openai
        if not self.base_url:
            self.base_url = "http://127.0.0.1:11434" if protocol == "ollama" else "http://127.0.0.1:8080/v1"
        if protocol == "openai":
            self.route_provider = "local-openai"
        self.coordinate_space = coordinate_mode(self.model)

    def _ready(self) -> tuple[bool, str]:
        if not is_loopback_url(self.base_url):
            return False, "Local vision server must be on this computer (127.0.0.1)."
        if _CLOUD_TAG.search(self.model or ""):
            return False, f"{self.model} runs in Ollama's cloud; pick an on-device model."
        return True, "ready"

    def build_request(self, session: Session, obs: Observation) -> tuple[str, dict[str, Any]]:
        mode = "pixels"
        system = jsonplan.PIXELS_SYSTEM
        if self.coordinate_space == "image":
            system = system.replace(
                "Coordinates are on a 0..1000 grid over the screenshot (0,0 top-left, 1000,1000 bottom-right).",
                f"Coordinates are pixels of the {obs.geometry.image_w}x{obs.geometry.image_h} screenshot.")
        prompt = jsonplan.build_user_prompt(session.goal, obs, session.history, session.steps)
        schema = jsonplan.action_schema(mode)
        if self.protocol == "ollama":
            body: dict[str, Any] = {
                "model": self.model, "stream": False, "format": schema,
                "options": {"temperature": 0.0, "num_predict": 256},
                "messages": [{"role": "system", "content": system},
                             {"role": "user", "content": prompt, "images": [obs.screenshot_b64]}],
            }
            if self.coordinate_space == "image":
                body["format"] = "json"  # schema caps x/y at 1000; pixel models need the raw range
            return self.base_url.rstrip("/") + "/api/chat", body
        body = {
            "model": self.model or "default", "temperature": 0.0, "max_tokens": 256,
            "messages": [{"role": "system", "content": system},
                         {"role": "user", "content": [
                             {"type": "text", "text": prompt},
                             {"type": "image_url", "image_url": {"url": f"data:{obs.screenshot_mime};base64,{obs.screenshot_b64}"}}]}],
        }
        return self.base_url.rstrip("/") + "/chat/completions", body

    @staticmethod
    def reply_text(data: dict[str, Any]) -> str:
        if isinstance(data.get("message"), dict):
            return str(data["message"].get("content") or "")
        ch = data.get("choices") or []
        if ch:
            return str((ch[0].get("message") or {}).get("content") or "")
        raise ProviderError("local model returned no message")

    def parse_response(self, data: dict[str, Any], obs: Observation) -> StepResult:
        obj = jsonplan.parse_reply(self.reply_text(data))
        if self.coordinate_space == "image":
            for k in ("x", "x2"):
                if obj.get(k) is not None:
                    obj["_coord_space"] = "tars"
            act = jsonplan.to_action(obj, obs, mode="pixels", tars_scale=0)
        else:
            act = jsonplan.to_action(obj, obs, mode="pixels")
        return _single(act, f"{self.protocol}:{self.model}")

    def _step(self, session: Session, obs: Observation) -> StepResult:
        if not obs.has_image:
            raise ProviderUnavailable("Local vision model needs a screenshot.")
        url, body = self.build_request(session, obs)
        if not is_loopback_url(url):
            raise ProviderUnavailable("refusing to send a screenshot to a non-loopback address")
        return self.parse_response(self.transport(url, body, {}, self.timeout), obs)
