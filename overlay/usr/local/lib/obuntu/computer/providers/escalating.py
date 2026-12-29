"""CPU-floor-first escalating Pilot provider.

Wraps a lightweight local CPU text/AT-SPI2/DOM planner (`fast`, e.g. `TextOnlyPlanner` on a
loopback CPU-only model) in front of a local GPU vision-language model (`strong`, e.g.
`LocalVisionPilot`).

Lifecycle per task (opt-in via `OBUNTU_PILOT_CPU_FIRST=1` or `policy["computer"]["cpu_first"]`):
  * On rich AT-SPI2/CDP screens (`>= RICH_TREE` elements, `obs.has_image == False`), steps plan on
    `fast` using exact element IDs — never capturing a screenshot and never waking the GPU VLM
    (pairs with idle VRAM eviction on `obuntu-pilot-actor`).
  * As soon as a step hits a thin/unlabelled screen (canvas, games, Electron -> `obs.has_image`),
    or a step fails, repeats, or produces an unusable answer (`escalate()`), the session latches
    onto `strong` for the rest of the task.
  * Strict local-only & CPU-enforced guarantees:
      - Rejects cloud-proxied Ollama tags (`*-cloud`) and non-loopback endpoints unconditionally.
      - Ollama CPU tier explicitly passes `options.num_gpu = 0` so Ollama keeps the model on CPU
        (0 MiB VRAM) even on GPU-equipped machines.
      - `local-openai` CPU tier requires an explicit loopback `OBUNTU_PILOT_CPU_URL` (a dedicated
        CPU-only server) and never reuses a remote URL.
"""
from __future__ import annotations

import os
import re
from typing import Any

from .base import (
    Observation,
    PilotProvider,
    ProviderError,
    ProviderUnavailable,
    Session,
    StepResult,
    Transport,
    default_policy,
    http_post_json,
    is_loopback_url,
)
from .text_planner import TextOnlyPlanner

_CLOUD_TAG = re.compile(r"(?:^|[-:/.])cloud(?:$|[:/.-])", re.I)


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


def _configured_cpu_url(pid: str, policy: dict[str, Any] | None = None) -> str:
    env_url = (os.environ.get("OBUNTU_PILOT_CPU_URL") or "").strip()
    if env_url:
        return env_url
    pol_url = str(((policy or {}).get("computer") or {}).get("cpu_url") or "").strip()
    if pol_url:
        return pol_url
    if pid == "ollama":
        try:
            from ai import providers as ap  # type: ignore
            u = str((ap.load_user_providers().get("providers", {}).get("ollama") or {}).get("base_url") or "").strip()
            if u:
                return u
        except Exception:
            pass
        return "http://127.0.0.1:11434"
    # local-openai requires an explicit dedicated loopback CPU URL so we never hit a remote endpoint
    # or accidentally wake the GPU VLM server.
    return ""


def build_local_cpu_planner(
    pid: str,
    model: str,
    *,
    policy: dict[str, Any] | None = None,
    base_url: str | None = None,
    transport: Transport | None = None,
    timeout: int = 45,
) -> TextOnlyPlanner | None:
    """Build a strictly loopback, CPU-enforced `TextOnlyPlanner`, or None if unsafe/unconfigured."""
    if pid not in ("ollama", "local-openai") or not model:
        return None
    if _CLOUD_TAG.search(model):
        return None
    url = (base_url if base_url is not None else _configured_cpu_url(pid, policy)).strip().rstrip("/")
    if not url or not is_loopback_url(url):
        return None
    tx = transport or http_post_json

    if pid == "ollama":
        endpoint = url if url.endswith("/api/chat") else url + "/api/chat"

        def complete_ollama(messages: list[dict[str, str]], system: str, schema: dict[str, Any]) -> tuple[str, str]:
            body = {
                "model": model,
                "stream": False,
                "think": False,
                "format": schema,
                "options": {"temperature": 0.0, "num_predict": 384, "num_gpu": 0},
                "messages": [{"role": "system", "content": system}] + list(messages),
            }
            try:
                data = tx(endpoint, body, {}, timeout)
            except ProviderError as e:
                if "think" in body and str(e).startswith(("HTTP 400:", "HTTP 422:")):
                    body.pop("think", None)
                    data = tx(endpoint, body, {}, timeout)
                else:
                    raise
            msg = data.get("message") if isinstance(data, dict) else None
            if not isinstance(msg, dict) or not str(msg.get("content") or "").strip():
                raise ProviderError("CPU Ollama planner returned no message")
            return str(msg["content"]), f"ollama-cpu:{model}"

        return TextOnlyPlanner(route_provider="ollama", model=model, complete=complete_ollama)

    if url.endswith("/chat/completions"):
        endpoint = url
    elif url.endswith("/v1"):
        endpoint = url + "/chat/completions"
    else:
        endpoint = url + "/v1/chat/completions"

    def complete_openai(messages: list[dict[str, str]], system: str, schema: dict[str, Any]) -> tuple[str, str]:
        body: dict[str, Any] = {
            "model": model,
            "temperature": 0.0,
            "max_tokens": 384,
            "chat_template_kwargs": {"enable_thinking": False},
            "messages": [{"role": "system", "content": system}] + list(messages),
        }
        try:
            data = tx(endpoint, body, {}, timeout)
        except ProviderError as e:
            if "chat_template_kwargs" in body and str(e).startswith(("HTTP 400:", "HTTP 422:")):
                body.pop("chat_template_kwargs", None)
                data = tx(endpoint, body, {}, timeout)
            else:
                raise
        ch = data.get("choices") if isinstance(data, dict) else None
        if not ch:
            raise ProviderError("CPU local-openai planner returned no choices")
        content = str(((ch[0] or {}).get("message") or {}).get("content") or "")
        if not content.strip():
            raise ProviderError("CPU local-openai planner returned empty message")
        return content, f"local-cpu:{model}"

    return TextOnlyPlanner(route_provider="local-openai", model=model, complete=complete_openai)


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
