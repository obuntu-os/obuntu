"""
Obuntu Pilot computer-use backends.

    from computer.providers import choose, list_backends
    backend, why = choose("anthropic:claude-opus-5-5")      # or None -> AI Hub "computer" route
    session = backend.start("Open my Downloads folder")
    result = backend.step(session, observation)               # -> StepResult(actions=[PilotAction...])
    ... run result.actions through the safety gate + actuator ...
    session.record([ActionOutcome(a.call_id, ok=True) for a in result.actions])

Every AI Hub route maps to a backend. Routes without a native computer-use tool, and every
cloud route while screenshots are kept on this computer, fall back to the text-only planner
(accessibility tree + window state, no images), so "all providers" genuinely work.
"""
from __future__ import annotations

from typing import Any

from .anthropic import AnthropicComputerUse, ClaudeSubscription
from .base import (
    ActionOutcome,
    Geometry,
    Observation,
    PilotAction,
    PilotProvider,
    PrivacyBlocked,
    ProviderError,
    ProviderUnavailable,
    Session,
    StepResult,
    default_policy,
    normalize_usage,
)
from .escalating import EscalatingProvider
from .gemini import GeminiComputerUse
from .local_vlm import LocalVisionPilot
from .openai import CodexSubscription, OpenAIComputerUse
from .text_planner import TextOnlyPlanner

__all__ = [
    "ActionOutcome", "EscalatingProvider", "Geometry", "Observation", "PilotAction", "PilotProvider", "PrivacyBlocked",
    "ProviderError", "ProviderUnavailable", "Session", "StepResult", "BACKENDS", "make", "choose",
    "list_backends", "for_route", "normalize_usage",
]

BACKENDS: dict[str, type[PilotProvider]] = {
    "anthropic-cu": AnthropicComputerUse,
    "openai-cu": OpenAIComputerUse,
    "gemini-cu": GeminiComputerUse,
    "claude-sub": ClaudeSubscription,
    "codex-sub": CodexSubscription,
    "local-vlm": LocalVisionPilot,
    "text": TextOnlyPlanner,
}

# AI Hub provider id -> Pilot backend id
ROUTE_MAP = {
    "anthropic": "anthropic-cu",
    "openai": "openai-cu",
    "gemini": "gemini-cu",
    "claude-sub": "claude-sub",
    "codex-sub": "codex-sub",
    "ollama": "local-vlm",
    "local-openai": "local-vlm",
}

VISION_HINTS = ("vl", "vision", "llava", "ui-tars", "uitars", "gemma3", "gemma-3", "minicpm-v", "moondream", "pixtral")


def _split(spec: str) -> tuple[str, str]:
    spec = (spec or "").strip()
    if ":" in spec:
        pid, _, model = spec.partition(":")
        return pid.strip(), model.strip()
    return spec, ""


def make(backend_id: str, **kw: Any) -> PilotProvider:
    cls = BACKENDS.get(backend_id)
    if cls is None:
        raise ProviderUnavailable(f"unknown Pilot backend {backend_id!r}")
    return cls(**kw)


def for_route(spec: str, **kw: Any) -> PilotProvider:
    """Map an AI Hub route ("anthropic:claude-opus-5-5", "ollama:qwen3-vl:4b", "openrouter") to a backend."""
    pid, model = _split(spec)
    if pid in ("ollama", "local-openai"):
        if model and not any(h in model.lower() for h in VISION_HINTS):
            return TextOnlyPlanner(route_provider=pid, model=model, **kw)
        return LocalVisionPilot(protocol="ollama" if pid == "ollama" else "openai", model=model or None, **kw)
    bid = ROUTE_MAP.get(pid)
    if bid:
        return make(bid, model=model or None, **kw)
    if pid in BACKENDS:
        return make(pid, model=model or None, **kw)
    return TextOnlyPlanner(route_provider=pid or None, model=model or None, **kw)


def _computer_route() -> str:
    try:
        from ai import providers as ap  # type: ignore
        ucfg = ap.load_user_providers()
        return str((ucfg.get("routes") or {}).get("computer") or "")
    except Exception:
        return ""


def choose(spec: str | None = None, policy: dict[str, Any] | None = None, **kw: Any) -> tuple[PilotProvider, str]:
    """Pick the backend for a run. Returns (backend, note). Never raises for policy reasons:
    when the requested backend cannot run (e.g. cloud screenshots are off) it degrades to the
    text-only planner on the same route and says why in `note`."""
    policy = policy or default_policy()
    spec = spec or _computer_route() or "ollama"
    backend = for_route(spec, **kw)
    ok, why = backend.available(policy)
    if ok:
        return backend, ""
    if isinstance(backend, TextOnlyPlanner):
        raise ProviderUnavailable(why)
    pid, _model = _split(spec)
    if "screenshot" in why.lower():
        # Same route, same policy, just no images. The native CU model name is not a chat model
        # the route necessarily serves, so let the route pick its default text model.
        fallback = TextOnlyPlanner(route_provider=backend.route_provider or pid, **kw)
        return fallback, f"{backend.label}: {why}"
    if isinstance(backend, LocalVisionPilot):
        # Local vision server missing/unsafe -> plan from text on whatever local route exists.
        return TextOnlyPlanner(route_provider=None, **kw), f"{backend.label}: {why} Using the text-only planner."
    # Explicit cloud/subscription choice blocked by policy or missing key: say so, never reroute silently.
    raise ProviderUnavailable(why)


def list_backends(policy: dict[str, Any] | None = None) -> list[dict[str, Any]]:
    """Rows for the Pilot provider picker (QML reads this as JSON)."""
    policy = policy or default_policy()
    rows = []
    for bid, cls in BACKENDS.items():
        try:
            b = cls()
            ok, why = b.available(policy)
        except Exception as e:  # pragma: no cover - defensive
            b, ok, why = None, False, str(e)
        row = b.describe() if b else {"id": bid}
        row.update(ready=ok, reason="" if ok else why,
                   privacy="on-device" if (b and not b.sends_screenshots_off_device()) else
                   ("screenshots to cloud" if b and b.needs_screenshot else "text to cloud"))
        rows.append(row)
    return rows
