"""
Local vision-language models: Ollama (`/api/chat`) or any loopback OpenAI-compatible server
(llama.cpp `llama-server`, vLLM, LM Studio) serving Qwen3-VL, Qwen2.5-VL, UI-TARS, Gemma 3, etc.

Screenshots never leave the machine: the endpoint must be loopback and Ollama `*-cloud` tags are
refused. The model plans one action per turn (jsonplan). Coordinate conventions differ by family:
  * Qwen3-VL, UI-TARS v1, Gemini-style prompts: 0..1000 grid   -> "normalized"
  * Qwen2.5-VL, UI-TARS-1.5 / 2: pixels of the image we sent    -> "image"
"""
from __future__ import annotations

import base64
import io
import math
import os
import re
import time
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
_CASCADE_KINDS = frozenset({"click", "double_click", "triple_click", "right_click", "middle_click", "move"})
_PT_RE = re.compile(r"\(\s*(-?\d+(?:\.\d+)?)\s*,\s*(-?\d+(?:\.\d+)?)\s*\)")
_XY_RE = re.compile(r"['\"]?x['\"]?\s*[:=]\s*(-?\d+(?:\.\d+)?).*?['\"]?y['\"]?\s*[:=]\s*(-?\d+(?:\.\d+)?)", re.S)
_ZOOM_PROMPT = (
    "You are a GUI agent. Locate the exact click target inside this zoomed crop and answer "
    "only with its click point as (x, y) in relative coordinates from 0 to 1000.\n"
    "Instruction: {instr}"
)


# The question Obuntu's actors were trained on.
_POINT_PROMPT = (
    "You are a GUI agent. Locate the screen element for this instruction and answer only "
    "with its click point as (x, y) in relative coordinates from 0 to 1000.\n"
    "Instruction: {instr}"
)


def click_instruction(say: str, goal: str, first: bool = False) -> str:
    """What to look for: the whole request for the first click, later the caption of the step as well. The model's caption alone loses the request: for "the button right of View" it says
    "Clicking View", and the zoom then finds View."""
    say, goal = (say or "").strip(), (goal or "").strip()
    if first and goal:
        return goal
    return f"{say} (step towards: {goal})" if say and goal and say != goal else say or goal


def _crop_box_around(pt: tuple[float, float], w: int, h: int, crop_w: int, crop_h: int) -> tuple[int, int, int, int]:
    cw, ch = min(w, crop_w), min(h, crop_h)
    x0 = max(0, min(w - cw, int(round(pt[0] - cw / 2.0))))
    y0 = max(0, min(h - ch, int(round(pt[1] - ch / 2.0))))
    return x0, y0, x0 + cw, y0 + ch


def _needs_tight_refinement(
    p1: tuple[float, float],
    p2: tuple[float, float],
    crop_box: tuple[int, int, int, int],
    w: int,
    h: int,
    agree_thresh: float = 0.03,
    edge_margin: float = 0.15,
) -> bool:
    if math.hypot((p2[0] - p1[0]) / max(1, w), (p2[1] - p1[1]) / max(1, h)) > agree_thresh:
        return True
    cx0, cy0, cx1, cy1 = crop_box
    cw, ch = max(1, cx1 - cx0), max(1, cy1 - cy0)
    rx, ry = (p2[0] - cx0) / cw, (p2[1] - cy0) / ch
    return (
        (rx < edge_margin and cx0 > 0)
        or (rx > 1.0 - edge_margin and cx1 < w)
        or (ry < edge_margin and cy0 > 0)
        or (ry > 1.0 - edge_margin and cy1 < h)
    )


def _parse_crop_point(text: str, crop_w: int, crop_h: int) -> tuple[float, float] | None:
    m = _PT_RE.search(text or "") or _XY_RE.search(text or "")
    if not m:
        return None
    x, y = float(m.group(1)), float(m.group(2))
    if 0.0 <= x <= 1.0 and 0.0 <= y <= 1.0:
        return x * crop_w, y * crop_h
    if 0.0 <= x <= 1000.0 and 0.0 <= y <= 1000.0:
        return (x / 1000.0) * crop_w, (y / 1000.0) * crop_h
    return None


def _cascade_enabled() -> bool:
    return os.environ.get("OBUNTU_GROUND_CASCADE", "on").strip().lower() not in ("0", "off", "no", "false")


# On a machine where one look takes this long (no usable GPU), two or three more looks per click cost
# more than they are worth.
CASCADE_MAX_STEP_S = 8.0
# Obuntu's actors: when the click answer is at least this sure, zooming in did not make it better
# (groundcua-dev, 741 screens: chosen on one half, checked on the other).
CONFIDENT_POINT = 0.35


def point_confidence(data: dict[str, Any]) -> float:
    """How sure the model was of "(x, y)": the less certain axis, by its first two digits. 0.0 when not reported."""
    try:
        tokens = [(str(t["token"]), float(t["logprob"])) for t in data["choices"][0]["logprobs"]["content"]]
    except (KeyError, IndexError, TypeError, ValueError):
        return 0.0
    owner = [i for i, (piece, _) in enumerate(tokens) for _ in piece]
    m = re.search(r"\(\s*(\d+)\s*,\s*(\d+)", "".join(piece for piece, _ in tokens))
    if not m:
        return 0.0
    axes = (dict.fromkeys(owner[m.start(g):min(m.end(g), m.start(g) + 2)]) for g in (1, 2))
    return min(math.exp(sum(tokens[i][1] for i in ids)) for ids in axes)


def coordinate_mode(model: str) -> str:
    m = (model or "").lower()
    return "image" if any(f in m for f in IMAGE_PIXEL_FAMILIES) else "normalized"


def _probe_models(base_url: str, protocol: str) -> list[str] | None:
    """Loopback-only, 0.8 s: which models does the local server offer? None = unreachable."""
    import json as _json
    import urllib.request as _ur
    if not is_loopback_url(base_url):
        return None
    url = base_url.rstrip("/") + ("/api/tags" if protocol == "ollama" else "/models")
    try:
        with _ur.urlopen(url, timeout=0.8) as r:
            data = _json.loads(r.read().decode("utf-8"))
    except Exception:
        return None
    if protocol == "ollama":
        return [str(m.get("name", "")) for m in data.get("models") or []]
    return [str(m.get("id", "")) for m in data.get("data") or []]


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

    def __init__(self, *, protocol: str = "ollama", probe: Any = None, **kw: Any) -> None:
        self.probe = probe  # callable(url) -> list[str] of served model names, or None if unreachable
        super().__init__(**kw)
        self.protocol = protocol  # ollama | openai
        if not self.base_url:
            self.base_url = "http://127.0.0.1:11434" if protocol == "ollama" else "http://127.0.0.1:8080/v1"
        if protocol == "openai":
            self.route_provider = "local-openai"
        self.coordinate_space = coordinate_mode(self.model)
        self._served: list[str] | None = None

    def _is_obuntu_actor(self) -> bool:
        """Only Obuntu's own actors get the picture-first prompts: they were not measured on other models."""
        if self.protocol != "openai" or self.coordinate_space != "normalized":
            return False
        if self._served is None:
            self._served = (self.probe or _probe_models)(self.base_url, self.protocol) or []
        return any("obuntu-actor" in name.lower() for name in [self.model or "", *self._served])

    def _ready(self) -> tuple[bool, str]:
        if not is_loopback_url(self.base_url):
            return False, "Local vision server must be on this computer (127.0.0.1)."
        if _CLOUD_TAG.search(self.model or ""):
            return False, f"{self.model} runs in Ollama's cloud; pick an on-device model."
        served = (self.probe or _probe_models)(self.base_url, self.protocol)
        if served is None:
            what = "Ollama is not running or not installed" if self.protocol == "ollama" else "No local model server is running"
            return False, f"{what}. Install a local vision model to use this."
        m = self.model or ""
        if self.protocol == "ollama" and m and not any(
                n == m or n.startswith(m + "-") or (":" not in m and n.split(":")[0] == m) for n in served):
            return False, f"{self.model} is not installed yet. Install a local vision model to use this."
        return True, "ready"

    def build_request(self, session: Session, obs: Observation) -> tuple[str, dict[str, Any]]:
        return self._plan_request(session, obs, picture_first=self._is_obuntu_actor())

    def _plan_request(self, session: Session, obs: Observation, *, picture_first: bool) -> tuple[str, dict[str, Any]]:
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
        if picture_first:
            # Picture first: more accurate, and the click question that follows finds the picture still in memory.
            return self.base_url.rstrip("/") + "/chat/completions", self._picture_question(
                f"data:{obs.screenshot_mime};base64,{obs.screenshot_b64}", system + "\n\n" + prompt, 256)
        body = {
            "model": self.model or "default", "temperature": 0.0, "max_tokens": 256,
            "messages": [{"role": "system", "content": system},
                         {"role": "user", "content": [
                             {"type": "text", "text": prompt},
                             {"type": "image_url", "image_url": {"url": f"data:{obs.screenshot_mime};base64,{obs.screenshot_b64}"}}]}],
        }
        return self.base_url.rstrip("/") + "/chat/completions", body

    def _picture_question(self, image_url: str, text: str, max_tokens: int) -> dict[str, Any]:
        return {"model": self.model or "default", "temperature": 0.0, "max_tokens": max_tokens,
                "messages": [{"role": "user", "content": [{"type": "image_url", "image_url": {"url": image_url}},
                                                          {"type": "text", "text": text}]}]}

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

    def _query_crop(self, url: str, crop_b64: str, instr: str) -> str:
        if self._is_obuntu_actor():
            body = self._picture_question(f"data:image/png;base64,{crop_b64}", _POINT_PROMPT.format(instr=instr), 48)
            return self.reply_text(self.transport(url, body, {}, self.timeout))
        prompt = _ZOOM_PROMPT.format(instr=instr)
        if self.protocol == "ollama":
            body = {
                "model": self.model, "stream": False,
                "options": {"temperature": 0.0, "num_predict": 48},
                "messages": [{"role": "user", "content": prompt, "images": [crop_b64]}],
            }
        else:
            body = {
                "model": self.model or "default", "temperature": 0.0, "max_tokens": 48,
                "messages": [{"role": "user", "content": [
                    {"type": "image_url", "image_url": {"url": f"data:image/png;base64,{crop_b64}"}},
                    {"type": "text", "text": prompt},
                ]}],
            }
        return self.reply_text(self.transport(url, body, {}, self.timeout))

    def _point_again(self, url: str, session: Session, obs: Observation, res: StepResult) -> bool:
        """Ask for the click in the form the actor was trained on; the plan's own point is only the fallback.
        True when the answer is sure enough to click without zooming in."""
        act = res.actions[0] if res.actions else None
        if not _cascade_enabled() or act is None or act.kind not in _CASCADE_KINDS or act.x is None or act.y is None:
            return False
        try:
            body = self._picture_question(f"data:{obs.screenshot_mime};base64,{obs.screenshot_b64}",
                                          _POINT_PROMPT.format(instr=click_instruction(act.say, session.goal, not session.history)), 48)
            data = self.transport(url, {**body, "logprobs": True}, {}, self.timeout)
            pt = _parse_crop_point(self.reply_text(data), 1000, 1000)
            if pt is not None:
                act.x, act.y = obs.geometry.from_normalized(*pt)
                return point_confidence(data) >= CONFIDENT_POINT
        except Exception:
            pass  # best-effort, like the zoom: never lose the planned action
        return False

    def _refine_ground_cascade(self, url: str, session: Session, obs: Observation, res: StepResult) -> StepResult:
        """3-stage GroundCascade: native-res 1024px zoom + selective 512px tight-crop refinement.

        Crops come from the full-resolution capture: the copy sent for stage 1 is at most
        `max_image_edge` wide, too small to zoom into.
        """
        if not _cascade_enabled() or not obs.screenshot_b64 or not res.actions:
            return res
        act = res.actions[0]
        if act.kind not in _CASCADE_KINDS or act.x is None or act.y is None:
            return res
        try:
            from PIL import Image  # type: ignore
            src = obs.screenshot_path or io.BytesIO(base64.b64decode(obs.screenshot_b64))
            with Image.open(src) as raw:
                im = raw.convert("RGB")
        except Exception:
            return res
        w, h = im.size
        crop_w, tight_w = 1024, 512
        if max(w, h) < int(crop_w * 1.4):
            return res

        # Map logical desktop click -> image pixel space
        g = obs.geometry
        ix = (act.x - g.origin_x) * (w / max(1, g.width))
        iy = (act.y - g.origin_y) * (h / max(1, g.height))
        p1 = (max(0.0, min(float(w - 1), ix)), max(0.0, min(float(h - 1), iy)))
        instr = click_instruction(act.say, session.goal, not session.history) if self._is_obuntu_actor() else (act.say or session.goal or "").strip()
        if not instr:
            return res

        try:
            cx0, cy0, cx1, cy1 = _crop_box_around(p1, w, h, crop_w, int(crop_w * 0.65))
            buf = io.BytesIO()
            im.crop((cx0, cy0, cx1, cy1)).save(buf, format="PNG")
            pt2 = _parse_crop_point(
                self._query_crop(url, base64.b64encode(buf.getvalue()).decode(), instr),
                cx1 - cx0, cy1 - cy0,
            )
            if pt2 is None:
                return res
            p2 = (cx0 + pt2[0], cy0 + pt2[1])
            best = p2
            if _needs_tight_refinement(p1, p2, (cx0, cy0, cx1, cy1), w, h):
                tx0, ty0, tx1, ty1 = _crop_box_around(p2, w, h, tight_w, int(tight_w * 0.65))
                buf3 = io.BytesIO()
                im.crop((tx0, ty0, tx1, ty1)).save(buf3, format="PNG")
                pt3 = _parse_crop_point(
                    self._query_crop(url, base64.b64encode(buf3.getvalue()).decode(), instr),
                    tx1 - tx0, ty1 - ty0,
                )
                if pt3 is not None:
                    best = (tx0 + pt3[0], ty0 + pt3[1])
            act.x, act.y = g.clamp(
                g.origin_x + best[0] * (g.width / max(1, w)),
                g.origin_y + best[1] * (g.height / max(1, h)),
            )
        except Exception:
            return res  # refinement is best-effort; never lose the Stage-1 action
        return res

    def _confirm_done(self, session: Session, obs: Observation, res: StepResult) -> StepResult:
        """Picture-first plans aim better but call unfinished tasks done far too often. The text-first plan does that
        no more than before, so "done" needs both; when it disagrees, its action is the next step."""
        if not res.done:
            return res
        url, body = self._plan_request(session, obs, picture_first=False)
        try:
            return self.parse_response(self.transport(url, body, {}, self.timeout), obs)
        except ProviderUnavailable:
            raise
        except ProviderError:
            return res  # no readable second opinion

    def _step(self, session: Session, obs: Observation) -> StepResult:
        if not obs.has_image:
            raise ProviderUnavailable("Local vision model needs a screenshot.")
        url, body = self.build_request(session, obs)
        if not is_loopback_url(url):
            raise ProviderUnavailable("refusing to send a screenshot to a non-loopback address")
        t0 = time.monotonic()
        res = self.parse_response(self.transport(url, body, {}, self.timeout), obs)
        slow = time.monotonic() - t0 > CASCADE_MAX_STEP_S
        if self._is_obuntu_actor():
            res = self._confirm_done(session, obs, res)
        if slow:
            return res
        if self._is_obuntu_actor() and self._point_again(url, session, obs, res):
            return res
        return self._refine_ground_cascade(url, session, obs, res)
