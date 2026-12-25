"""CPU-floor-first escalating Pilot provider.

Wraps a lightweight local CPU text/AT-SPI2/DOM planner (`fast`, e.g. `TextOnlyPlanner` on a small
local model) in front of a local GPU vision-language model (`strong`, e.g. `LocalVisionPilot`).

Lifecycle per task (opt-in via `OBUNTU_PILOT_CPU_FIRST=1` or `policy["computer"]["cpu_first"]`):
  * On rich AT-SPI2/CDP screens (`>= RICH_TREE` elements, `obs.has_image == False`), steps plan on
    `fast` using exact element IDs — never capturing a screenshot and never waking the GPU VLM
    (pairs with idle VRAM eviction on `obuntu-pilot-actor`).
  * As soon as a step hits a thin/unlabelled screen (canvas, games, Electron -> `obs.has_image`),
    or a step fails, repeats, or produces an unusable answer (`escalate()`), the session latches
    onto `strong` for the rest of the task.
  * Strict local-only privacy: `sends_screenshots_off_device()` reflects both wrapped providers,
    and `resolve_backend()` only builds an `EscalatingProvider` from verified local providers.
"""
from __future__ import annotations

import os
from typing import Any

from .base import (
    Observation,
    PilotProvider,
    ProviderError,
    ProviderUnavailable,
    Session,
    StepResult,
    default_policy,
)


def enabled(policy: dict[str, Any] | None = None) -> bool:
    """Opt-in flag: OBUNTU_PILOT_CPU_FIRST=1/0, else policy computer.cpu_first, default False."""
    env = (os.environ.get("OBUNTU_PILOT_CPU_FIRST") or "").strip().lower()
    if env in ("1", "on", "yes", "true"):
        return True
    if env in ("0", "off", "no", "false"):
        return False
    v = ((policy or {}).get("computer") or {}).get("cpu_first")
    return bool(v) if isinstance(v, bool) else False


def cpu_spec(policy: dict[str, Any] | None = None) -> tuple[str, str]:
    """Local route (provider, model) for the CPU-floor planner.

    Checks `OBUNTU_PILOT_CPU_MODEL` (either `provider:model`, e.g. `ollama:qwen3:1.7b`, or a bare
    model name defaulting to `ollama`), else `policy["computer"]["cpu_model"]`.
    """
    raw = (os.environ.get("OBUNTU_PILOT_CPU_MODEL") or "").strip()
    if not raw:
        raw = str(((policy or {}).get("computer") or {}).get("cpu_model") or "").strip()
    if not raw:
        return "", ""
    if ":" in raw and raw.split(":", 1)[0] in ("ollama", "local-openai"):
        pid, _, model = raw.partition(":")
        return pid.strip(), model.strip()
    return "ollama", raw


class EscalatingProvider(PilotProvider):
    """Run rich accessibility-tree steps on `fast` (CPU, no image); escalate to `strong` (GPU VLM) on demand."""

    id = "cpu-first"
    label = "CPU-first (escalates to local vision)"
    kind = "local"
    route_provider = "ollama"
    native = False
    needs_screenshot = False
    coordinate_space = "elements"

    def __init__(self, fast: PilotProvider, strong: PilotProvider) -> None:
        super().__init__(model=strong.model or fast.model)
        self.fast = fast
        self.strong = strong
        self.route_provider = strong.route_provider or fast.route_provider or "ollama"
        self.max_image_edge = strong.max_image_edge
        if getattr(strong, "max_visual_tokens", 0):
            self.max_visual_tokens = getattr(strong, "max_visual_tokens", 0)
        self.kind = "local" if (fast.kind in ("local", "offline") and strong.kind in ("local", "offline")) else strong.kind

    def sends_screenshots_off_device(self) -> bool:
        return self.fast.sends_screenshots_off_device() or self.strong.sends_screenshots_off_device()

    def available(self, policy: dict[str, Any] | None = None) -> tuple[bool, str]:
        ok_s, why_s = self.strong.available(policy)
        if ok_s:
            return True, "ready"
        ok_f, _why_f = self.fast.available(policy)
        if ok_f:
            return True, "ready (CPU tier only)"
        return False, why_s

    def escalate(self, session: Session, why: str = "") -> bool:
        if session.state.get("escalated"):
            return self.strong.escalate(session, why)
        session.state["escalated"] = why or "hard step"
        return True

    def close(self, session: Session) -> None:
        for child in (self.fast, self.strong):
            try:
                child.close(session)
            except Exception:
                pass

    def _step(self, session: Session, obs: Observation) -> StepResult:
        policy = session.state.get("_policy") or default_policy()
        if session.state.get("escalated") or obs.has_image:
            if not session.state.get("escalated"):
                session.state["escalated"] = "needs vision"
            return self.strong._step(session, self.strong.guard_observation(obs, policy))
        try:
            return self.fast._step(session, self.fast.guard_observation(obs, policy))
        except ProviderUnavailable as e:
            # Raise ProviderError (not ProviderUnavailable) so pilot_loop calls escalate(), sets
            # look_next=True, captures a screenshot, and retries on `strong` on the next turn.
            raise ProviderError(f"CPU planner unavailable ({e}); escalating to vision") from e

    @property
    def tag(self) -> str:
        return f"cpu-first:{self.fast.model or self.fast.id}->{self.strong.model or self.strong.id}"
