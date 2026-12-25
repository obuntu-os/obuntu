"""
Text-only planner: no screenshots, ever.

Plans from the accessibility tree (AT-SPI + CDP elements), hyprctl window/workspace state and
browser tabs that perception.format_for_model() already renders inside `<screen untrusted>`.
The model picks element IDs, so it works with any text model on any AI Hub route — local
Ollama, a subscription CLI or a cloud API — and is the default when cloud screenshots are off.

The actual completion goes through ai.providers.chat_complete (policy gates, PII redaction,
fallback chain, usage accounting) unless a `complete` callable is injected (tests).
"""
from __future__ import annotations

import dataclasses
from typing import Any, Callable

from . import jsonplan
from .anthropic import _single
from .base import Observation, PilotProvider, ProviderError, Session, StepResult

Complete = Callable[[list[dict[str, str]], str, dict[str, Any]], tuple[str, str]]


def _default_complete(provider: str | None, model: str | None) -> Complete:
    def run(messages: list[dict[str, str]], system: str, schema: dict[str, Any]) -> tuple[str, str]:
        from ai import providers as ap  # type: ignore
        return ap.chat_complete(
            messages, system_prompt=system, role="computer", provider=provider, model=model,
            images_b64=None, json_schema=schema, temperature=0.0, think=False, max_tokens=384,
            timeout=60, task="computer-step",
        )
    return run


class TextOnlyPlanner(PilotProvider):
    id = "text"
    label = "Text-only (accessibility tree, no screenshots)"
    kind = "offline"          # never sends images; the chosen route enforces its own policy
    route_provider = ""
    native = False
    needs_screenshot = False
    coordinate_space = "elements"
    default_model = ""

    def __init__(self, *, route_provider: str | None = None, complete: Complete | None = None, **kw: Any) -> None:
        super().__init__(**kw)
        self.route = route_provider or None
        self._injected = complete is not None
        self.complete = complete or _default_complete(self.route, self.model or None)

    def _ready(self) -> tuple[bool, str]:
        if self._injected or self.route:
            return True, "ready"
        try:
            from ai import providers as ap  # type: ignore
            ai = ap.load_policy()
            if ap.build_candidate_chain(ai, role="computer", providers_status=ap.inspect_all_providers(ai)):
                return True, "ready"
        except Exception:
            return True, "ready"  # cannot tell; chat_complete will explain if nothing answers
        return False, "No AI model can plan yet. Install a local model or pick a route in AI Hub."

    def sends_screenshots_off_device(self) -> bool:
        return False

    def guard_observation(self, obs: Observation, policy: dict[str, Any]) -> Observation:
        return dataclasses.replace(obs, screenshot_b64="") if obs.has_image else obs

    def _step(self, session: Session, obs: Observation) -> StepResult:
        if not obs.a11y_text and not obs.active_window:
            raise ProviderError("Nothing to plan from: the accessibility tree is empty.")
        schema = jsonplan.action_schema("elements", obs.element_ids)
        prompt = jsonplan.build_user_prompt(
            session.goal, obs, session.history, session.steps, policy=session.state.get("_policy"),
        )
        raw, label = self.complete([{"role": "user", "content": prompt}], jsonplan.ELEMENTS_SYSTEM, schema)
        if label == "offline":
            raise ProviderError(raw or "No AI backend available.")
        obj = jsonplan.parse_reply(raw)
        el = str(obj.get("element_id") or "")
        if el and el != "none" and obs.element_ids and el not in obs.element_ids:
            raise ProviderError(f"model picked {el!r}, which is not on screen")
        res = _single(jsonplan.to_action(obj, obs, mode="elements"), label)
        # chat_complete already wrote this call to the usage log; the loop only adds it to the task.
        res.usage = {"in": (len(prompt) + len(jsonplan.ELEMENTS_SYSTEM)) // 4, "out": len(raw) // 4,
                     "estimated": True, "recorded": not self._injected}
        return res
