"""
Common interface for Obuntu Pilot computer-use backends.

Every backend turns (goal, observation, its own conversation state) into a list of
PilotActions in *logical desktop pixels* (or Obuntu element IDs for the text planner).
Backends never execute anything and never capture the screen: the agent loop owns
perception, safety gates, approvals and the actuator. That keeps the adapters pure
and testable with recorded responses.

Privacy: a screenshot only reaches a non-local backend when the policy says
[computer].allow_cloud_screenshots = true. `guard_observation()` enforces that in one
place; every adapter calls it before building a request.
"""
from __future__ import annotations

import dataclasses
import json
import os
import re
import subprocess
import urllib.error
import urllib.parse
import urllib.request
from typing import Any, Callable

# Actions an adapter may emit. Pixel actions use x/y (and x2/y2 for drag);
# semantic actions mirror computer.agent.ACTION_NAMES so the existing loop can run them.
PIXEL_KINDS = (
    "click", "double_click", "triple_click", "right_click", "middle_click",
    "move", "drag", "scroll", "type", "key", "wait", "screenshot",
)
SEMANTIC_KINDS = (
    "open_app", "open_url", "focus_window", "switch_tab", "recipe", "macro", "set",
    "element_click", "element_type", "hover", "extract_text", "locate_visual",
)
CONTROL_KINDS = ("done", "ask_user", "noop")
ALL_KINDS = PIXEL_KINDS + SEMANTIC_KINDS + CONTROL_KINDS

Transport = Callable[[str, dict[str, Any], dict[str, str], int], dict[str, Any]]
Runner = Callable[..., "subprocess.CompletedProcess[str]"]


class ProviderUnavailable(RuntimeError):
    """The backend cannot run right now (no key, blocked by policy, CLI missing...)."""


class PrivacyBlocked(ProviderUnavailable):
    """The step would send a screenshot somewhere the user's policy does not allow."""


class ProviderError(RuntimeError):
    """The backend answered but the answer is unusable (HTTP error, refusal, bad JSON)."""


# ---------------------------------------------------------------------------
# Geometry: model coordinate space -> logical desktop pixels
# ---------------------------------------------------------------------------

@dataclasses.dataclass
class Geometry:
    """Where the image the model saw sits on the desktop.

    origin/size are the captured region in logical Hyprland pixels; image_w/h is the size
    of the (possibly downscaled) image actually sent. A model that answers in image pixels
    goes through from_image(); one that answers on a 0..1000 grid goes through from_normalized().
    """
    origin_x: int = 0
    origin_y: int = 0
    width: int = 1920
    height: int = 1080
    image_w: int = 0
    image_h: int = 0

    def __post_init__(self) -> None:
        self.width = max(1, int(self.width))
        self.height = max(1, int(self.height))
        if not self.image_w or not self.image_h:
            self.image_w, self.image_h = self.width, self.height

    def clamp(self, x: float, y: float) -> tuple[int, int]:
        cx = min(max(int(round(x)), self.origin_x), self.origin_x + self.width - 1)
        cy = min(max(int(round(y)), self.origin_y), self.origin_y + self.height - 1)
        return cx, cy

    def from_image(self, x: float, y: float) -> tuple[int, int]:
        sx = self.width / max(1, self.image_w)
        sy = self.height / max(1, self.image_h)
        return self.clamp(self.origin_x + float(x) * sx, self.origin_y + float(y) * sy)

    def from_normalized(self, x: float, y: float, scale: float = 1000.0) -> tuple[int, int]:
        return self.clamp(
            self.origin_x + float(x) / scale * self.width,
            self.origin_y + float(y) / scale * self.height,
        )

    @staticmethod
    def fit(width: int, height: int, max_edge: int, max_tokens: int = 0) -> tuple[int, int]:
        """Image size to send so the provider never has to (or refuses to) downscale."""
        w, h = max(1, int(width)), max(1, int(height))
        r = min(1.0, max_edge / max(w, h)) if max_edge else 1.0
        if max_tokens:
            while r > 0.05 and (-(-int(w * r) // 28)) * (-(-int(h * r) // 28)) > max_tokens:
                r *= 0.95
        return max(1, int(w * r)), max(1, int(h * r))


# ---------------------------------------------------------------------------
# Data passed in and out of adapters
# ---------------------------------------------------------------------------

@dataclasses.dataclass
class Observation:
    """What the agent loop hands an adapter for one step.

    screenshot_b64 is empty unless the loop captured one AND policy allows this backend to
    see it. a11y_text is the fenced `<screen untrusted>` block from perception.format_for_model.
    """
    a11y_text: str = ""
    element_ids: list[str] = dataclasses.field(default_factory=list)
    active_window: dict[str, Any] = dataclasses.field(default_factory=dict)
    screenshot_b64: str = ""
    screenshot_mime: str = "image/png"
    # Full-resolution capture on disk (sensitive areas already blacked out). The loop sets it only for
    # on-device backends, which zoom into it; screenshot_b64 may be a much smaller copy.
    screenshot_path: str = ""
    geometry: Geometry = dataclasses.field(default_factory=Geometry)
    url: str = ""
    cursor: tuple[int, int] | None = None
    # Same accessibility text (and picture) as the previous step: adapters that keep the
    # conversation (one CLI per task) send a one-line "unchanged" note instead of it again.
    screen_unchanged: bool = False
    # Confidential apps visible on the captured workspace (cloud_guard). Set by the loop; the
    # adapters re-check the active window too, so a picture can never leave with one of them on it.
    blocked_apps: list[str] = dataclasses.field(default_factory=list)
    # Optional semantic hint retrieved from local episodic memory (episodic_memory.py); read-only.
    memory_hint: str = ""

    @property
    def has_image(self) -> bool:
        return bool(self.screenshot_b64)


@dataclasses.dataclass
class PilotAction:
    kind: str
    x: int | None = None
    y: int | None = None
    x2: int | None = None
    y2: int | None = None
    element_id: str = ""
    target: str = ""
    text: str = ""
    keys: str = ""            # normalised combo, e.g. "Ctrl+L"
    modifiers: str = ""       # held during a click/scroll, e.g. "Shift"
    direction: str = ""
    amount: int = 0
    repeat: int = 1
    seconds: float = 0.0
    submit: bool = False
    say: str = ""
    call_id: str = ""
    approval_reason: str = ""  # provider-side safety check that needs the user's OK
    raw: dict[str, Any] = dataclasses.field(default_factory=dict)

    def __post_init__(self) -> None:
        if self.kind not in ALL_KINDS:
            raise ProviderError(f"unknown action kind {self.kind!r}")

    def caption(self) -> str:
        if self.say:
            return self.say[:80]
        k = self.kind.replace("_", " ")
        if self.kind in ("type", "element_type"):
            return f"Typing “{self.text[:32]}”"
        if self.kind == "element_click":
            return f"Clicking {self.element_id}"
        if self.kind == "key":
            return f"Pressing {self.keys}"
        if self.kind == "scroll":
            return f"Scrolling {self.direction}"
        if self.kind == "set":
            return f"Setting {self.target} to {self.text[:32]}"
        if self.x is not None:
            return f"{k.capitalize()} at {self.x},{self.y}"
        return k.capitalize()

    def to_agent_action(self) -> dict[str, Any]:
        """Convert to the dict shape computer.agent's executor and safety gate understand."""
        a: dict[str, Any] = {"say": self.caption()}
        pt = f"{self.x},{self.y}" if self.x is not None and self.y is not None else ""
        if self.kind in ("click", "double_click", "triple_click", "right_click", "middle_click"):
            a.update(action="click", element_id="none", target=pt)
            if self.kind != "click":
                a[self.kind.split("_")[0]] = True
            if self.modifiers:
                a["modifiers"] = self.modifiers
        elif self.kind == "move":
            a.update(action="hover", element_id="none", target=pt)
        elif self.kind == "drag":
            a.update(action="drag", element_id="none", target=pt, to_target=f"{self.x2},{self.y2}")
        elif self.kind == "scroll":
            a.update(action="scroll", direction=self.direction or "down", amount=max(1, self.amount or 3))
            if pt:
                a["target"] = pt
        elif self.kind == "type":
            a.update(action="type", element_id=self.element_id or "none", text=self.text, submit=self.submit)
        elif self.kind == "key":
            a.update(action="key", text=self.keys, repeat=max(1, self.repeat))
        elif self.kind in ("wait", "screenshot", "noop"):
            a.update(action="wait")
            if self.seconds:
                a["seconds"] = self.seconds
        elif self.kind == "element_click":
            a.update(action="click", element_id=self.element_id)
        elif self.kind == "element_type":
            a.update(action="type", element_id=self.element_id, text=self.text, submit=self.submit)
        elif self.kind in ("done", "ask_user"):
            a.update(action=self.kind, text=self.text)
        else:  # open_app, open_url, focus_window, switch_tab, recipe, macro, set, hover, extract_text, locate_visual
            a.update(action=self.kind)
            if self.target:
                a["target"] = self.target
            if self.text:
                a["text"] = self.text
            if self.element_id:
                a["element_id"] = self.element_id
        if self.approval_reason:
            a["provider_safety"] = self.approval_reason
        return a


@dataclasses.dataclass
class StepResult:
    actions: list[PilotAction]
    label: str
    done: bool = False
    message: str = ""
    question: str = ""
    usage: dict[str, Any] = dataclasses.field(default_factory=dict)

    @property
    def needs_approval(self) -> list[PilotAction]:
        return [a for a in self.actions if a.approval_reason]


def _num(d: Any, *path: str) -> int:
    for k in path:
        if not isinstance(d, dict):
            return 0
        d = d.get(k)
    try:
        return max(0, int(d or 0))
    except (TypeError, ValueError):
        return 0


def normalize_usage(usage: dict[str, Any] | None) -> dict[str, Any]:
    """Token counts from any provider's usage block -> {in, out, cached, estimated}; {} if none.
    Anthropic (input/output/cache_read_input_tokens, also the claude CLI's result event), OpenAI
    Responses and Chat (input/prompt, output/completion, *_details.cached_tokens), Gemini
    (usageMetadata) and Ollama (prompt_eval_count/eval_count). Counts only, never content."""
    u = usage or {}
    if not isinstance(u, dict) or not u:
        return {}
    if "promptTokenCount" in u or "candidatesTokenCount" in u:
        tin, tout, cached = _num(u, "promptTokenCount"), _num(u, "candidatesTokenCount"), _num(u, "cachedContentTokenCount")
    elif "prompt_eval_count" in u or "eval_count" in u:
        tin, tout, cached = _num(u, "prompt_eval_count"), _num(u, "eval_count"), 0
    elif "prompt_tokens" in u or "completion_tokens" in u:
        tin, tout = _num(u, "prompt_tokens"), _num(u, "completion_tokens")
        cached = _num(u, "prompt_tokens_details", "cached_tokens")
    elif "input_tokens" in u or "output_tokens" in u or "in" in u:
        if "in" in u:
            tin, tout, cached = _num(u, "in"), _num(u, "out"), _num(u, "cached")
        else:
            tout = _num(u, "output_tokens")
            cached = _num(u, "cache_read_input_tokens") or _num(u, "input_tokens_details", "cached_tokens")
            tin = _num(u, "input_tokens")
            if "cache_read_input_tokens" in u or "cache_creation_input_tokens" in u:
                # Anthropic counts cache reads/writes outside input_tokens; OpenAI includes them.
                tin += _num(u, "cache_read_input_tokens") + _num(u, "cache_creation_input_tokens")
    else:
        return {}
    if not (tin or tout):
        return {}
    return {"in": tin, "out": tout, "cached": min(cached, tin), "estimated": bool(u.get("estimated"))}


@dataclasses.dataclass
class ActionOutcome:
    """What happened when the loop ran one PilotAction; fed back on the next step."""
    call_id: str
    ok: bool = True
    detail: str = "OK"
    skipped: bool = False
    acknowledged: bool = False  # user approved the provider's safety check


@dataclasses.dataclass
class Session:
    goal: str
    provider_id: str
    model: str
    state: dict[str, Any] = dataclasses.field(default_factory=dict)
    history: list[str] = dataclasses.field(default_factory=list)  # short human-readable step log
    pending: list[PilotAction] = dataclasses.field(default_factory=list)
    outcomes: list[ActionOutcome] = dataclasses.field(default_factory=list)
    steps: int = 0

    def record(self, outcomes: list[ActionOutcome]) -> None:
        self.outcomes = list(outcomes)
        for o in outcomes:
            act = next((p for p in self.pending if p.call_id == o.call_id), None)
            what = act.caption() if act else o.call_id
            if act is not None and act.kind == "set":  # the model needs the verified before/after
                self.history.append(f"{what} -> {'ok' if o.ok else 'failed'}: {o.detail[:160]}")
                continue
            self.history.append(f"{what} -> {'ok' if o.ok else 'failed: ' + o.detail[:80]}")


# ---------------------------------------------------------------------------
# Policy & transports
# ---------------------------------------------------------------------------

def default_policy() -> dict[str, Any]:
    """Load /etc/obuntu/ai-policy.toml through ai.providers (falls back to the safest defaults)."""
    try:
        from ai import providers as ap  # type: ignore
        return ap.load_full_policy()
    except Exception:
        return {
            "ai": {"mode": "local", "allow_cloud_providers": False, "allow_subscriptions": False,
                   "approved_cloud_providers": [], "redact_pii": True},
            "computer": {"allow_cloud_screenshots": False},
        }


def policy_allows_kind(provider_id: str, kind: str, policy: dict[str, Any]) -> tuple[bool, str]:
    ai = policy.get("ai", {})
    if kind in ("local", "offline"):
        return True, "local"
    if str(ai.get("mode", "local")).lower() == "local":
        return False, "AI policy is local-only. Turn on hybrid mode in AI Hub to use this provider."
    if kind == "subscription" and not (ai.get("allow_subscriptions") or ai.get("allow_cloud_providers")):
        return False, "Subscriptions are turned off in the AI policy."
    if kind == "cloud" and not ai.get("allow_cloud_providers"):
        return False, "Cloud APIs are turned off in the AI policy."
    approved = ai.get("approved_cloud_providers") or []
    if approved and provider_id not in approved and provider_id.split("-")[0] not in approved:
        return False, f"{provider_id} is not on the approved provider list."
    return True, "allowed"


def _guard_hits(obs: Observation, policy: dict[str, Any]) -> list[str]:
    try:
        from .. import cloud_guard
        return cloud_guard.blocked_apps([], obs.active_window or {}, policy=policy)
    except Exception:
        return []


def cloud_screenshots_allowed(policy: dict[str, Any]) -> bool:
    return bool(policy.get("computer", {}).get("allow_cloud_screenshots", False))


def is_loopback_url(url: str) -> bool:
    try:
        host = (urllib.parse.urlparse(url).hostname or "").lower()
    except Exception:
        return False
    return host in ("127.0.0.1", "localhost", "::1")


def http_post_json(url: str, payload: dict[str, Any], headers: dict[str, str], timeout: int = 90) -> dict[str, Any]:
    req = urllib.request.Request(
        url, data=json.dumps(payload).encode("utf-8"),
        headers={"Content-Type": "application/json", **headers}, method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return json.loads(resp.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        body = ""
        try:
            body = e.read().decode("utf-8", errors="ignore")[:400]
        except Exception:
            pass
        raise ProviderError(f"HTTP {e.code}: {scrub(body) or e.reason}") from e
    except urllib.error.URLError as e:
        raise ProviderUnavailable(f"cannot reach {urllib.parse.urlparse(url).netloc}: {e.reason}") from e


_SECRET_RE = re.compile(r"(sk-[A-Za-z0-9_\-]{8,}|AIza[0-9A-Za-z_\-]{20,}|sk-ant-[A-Za-z0-9_\-]{8,}|Bearer\s+[A-Za-z0-9._\-]{12,})")


def scrub(text: str) -> str:
    """Never let a key echoed back in an error message reach logs or the HUD."""
    return _SECRET_RE.sub("[redacted]", text or "")


def key_lookup_default(provider_id: str) -> str:
    try:
        from ai import providers as ap  # type: ignore
        return ap.get_api_key(provider_id)
    except Exception:
        return ""


# ---------------------------------------------------------------------------
# Key-name normalisation shared by adapters
# ---------------------------------------------------------------------------

_KEY_ALIASES = {
    "return": "Return", "enter": "Return", "esc": "Escape", "escape": "Escape", "tab": "Tab",
    "space": "space", "backspace": "BackSpace", "delete": "Delete", "del": "Delete",
    "up": "Up", "down": "Down", "left": "Left", "right": "Right", "arrowup": "Up",
    "arrowdown": "Down", "arrowleft": "Left", "arrowright": "Right", "home": "Home", "end": "End",
    "pageup": "Page_Up", "page_up": "Page_Up", "pagedown": "Page_Down", "page_down": "Page_Down",
    "ctrl": "Ctrl", "control": "Ctrl", "alt": "Alt", "option": "Alt", "shift": "Shift",
    "super": "Super", "meta": "Super", "cmd": "Super", "command": "Super", "win": "Super",
}


def normalize_combo(keys: Any) -> str:
    """'ctrl+l' / ['CTRL','L'] / 'Control_L+a' -> 'Ctrl+L' style accepted by WaylandActuator.press_key."""
    if isinstance(keys, (list, tuple)):
        parts = [str(k) for k in keys]
    else:
        parts = re.split(r"\s*\+\s*", str(keys or "").strip())
    out = []
    for p in parts:
        if not p:
            continue
        low = re.sub(r"_[lr]$", "", p.lower())
        mapped = _KEY_ALIASES.get(low)
        if mapped:
            out.append(mapped)
        elif len(p) == 1:
            out.append(p.upper() if out else p)
        elif re.fullmatch(r"[fF]\d{1,2}", p):
            out.append(p.upper())
        else:
            out.append(p)
    return "+".join(out)


# ---------------------------------------------------------------------------
# The adapter base class
# ---------------------------------------------------------------------------

class PilotProvider:
    """Base adapter. Subclasses implement _first_request/_next_request/_parse or override step()."""

    id: str = "base"
    label: str = "Base"
    kind: str = "local"            # local | cloud | subscription | offline
    route_provider: str = ""       # ai.providers.PROVIDER_CATALOG id this rides on (key lookup, policy)
    needs_screenshot: bool = True  # cannot plan without an image
    native: bool = False           # provider has a first-party computer-use tool
    coordinate_space: str = "image"  # image | normalized | elements
    default_model: str = ""
    max_image_edge: int = 1568

    def __init__(
        self,
        *,
        model: str | None = None,
        base_url: str | None = None,
        transport: Transport | None = None,
        runner: Runner | None = None,
        key_lookup: Callable[[str], str] | None = None,
        timeout: int = 90,
    ) -> None:
        self.model = (model if model and model != "auto" else "") or self.default_model
        self.base_url = base_url or ""
        self.transport: Transport = transport or http_post_json
        self.runner = runner or subprocess.run
        self.key_lookup = key_lookup or key_lookup_default
        self.timeout = timeout

    # --- capability & policy -------------------------------------------------
    def describe(self) -> dict[str, Any]:
        return {
            "id": self.id, "label": self.label, "kind": self.kind, "native": self.native,
            "needs_screenshot": self.needs_screenshot, "coordinates": self.coordinate_space,
            "model": self.model, "route_provider": self.route_provider,
        }

    def sends_screenshots_off_device(self) -> bool:
        return self.kind != "local"

    def available(self, policy: dict[str, Any] | None = None) -> tuple[bool, str]:
        policy = policy or default_policy()
        ok, why = policy_allows_kind(self.route_provider or self.id, self.kind, policy)
        if not ok:
            return False, why
        if self.needs_screenshot and self.sends_screenshots_off_device() and not cloud_screenshots_allowed(policy):
            return False, ("Needs screenshots, and sending screenshots to cloud AI is off "
                           "(Settings → AI → Pilot privacy). The text-only planner still works.")
        return self._ready()

    def _ready(self) -> tuple[bool, str]:
        return True, "ready"

    def guard_observation(self, obs: Observation, policy: dict[str, Any]) -> Observation:
        """Strip or refuse the screenshot according to policy. Called before every request."""
        if self.sends_screenshots_off_device():
            hits = list(obs.blocked_apps) or _guard_hits(obs, policy)
            if hits:
                if self.needs_screenshot:
                    raise PrivacyBlocked(f"{self.label}: no screenshot sent, blocked sensitive app visible: "
                                         f"{', '.join(hits)}")
                return dataclasses.replace(obs, screenshot_b64="", blocked_apps=hits) if obs.has_image else obs
        if obs.has_image and self.sends_screenshots_off_device() and not cloud_screenshots_allowed(policy):
            if self.needs_screenshot:
                raise PrivacyBlocked(f"{self.label}: screenshots may not leave this computer (policy)")
            return dataclasses.replace(obs, screenshot_b64="")
        return obs

    # --- lifecycle -------------------------------------------------------------
    def start(self, goal: str) -> Session:
        return Session(goal=goal, provider_id=self.id, model=self.model)

    def escalate(self, session: Session, why: str = "") -> bool:
        """A step failed or kept repeating: move the rest of this task to a bigger model, if this
        backend picked a small one itself. True when it changed."""
        return False

    def close(self, session: Session) -> None:
        """End of task: release anything kept for the session (e.g. a persistent CLI). Idempotent."""

    def step(self, session: Session, obs: Observation, policy: dict[str, Any] | None = None) -> StepResult:
        policy = policy or default_policy()
        ok, why = self.available(policy)
        if not ok:
            raise ProviderUnavailable(why)
        obs = self.guard_observation(obs, policy)
        session.state["_policy"] = policy
        result = self._step(session, obs)
        session.steps += 1
        session.pending = list(result.actions)
        for i, a in enumerate(session.pending):
            if not a.call_id:
                a.call_id = f"s{session.steps}a{i}"
        return result

    def _step(self, session: Session, obs: Observation) -> StepResult:  # pragma: no cover - abstract
        raise NotImplementedError

    @property
    def tag(self) -> str:
        return f"{self.id}:{self.model or 'default'}"
