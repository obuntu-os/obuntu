"""
Obuntu Semantic-First Hybrid Computer Control Engine.
Designed so BOTH small/local/text-only AI models AND frontier models control
Ubuntu 26.04 + Hyprland reliably, transparently, and safely.

All runtime control files and transient captures live inside a strict 0700 per-user
directory under $XDG_RUNTIME_DIR/obuntu/computer/ (never world-writable /tmp).
"""
from __future__ import annotations

import dataclasses
import os
import pathlib
import shutil
from typing import Any


def waypilot_bin() -> str | None:
    """Returns path to the native zero-unsafe Rust `waypilot-core` helper when installed."""
    p = "/usr/bin/waypilot-core"
    if os.path.isfile(p) and os.access(p, os.X_OK):
        return p
    return shutil.which("waypilot-core")


def get_runtime_dir() -> pathlib.Path:
    xdg = os.environ.get("XDG_RUNTIME_DIR", "").strip()
    run_user = pathlib.Path(f"/run/user/{os.getuid()}")
    if xdg and pathlib.Path(xdg).is_dir():
        base = pathlib.Path(xdg) / "obuntu" / "computer"
    elif run_user.is_dir():
        base = run_user / "obuntu" / "computer"
    else:
        state_home = pathlib.Path(os.environ.get("XDG_STATE_HOME", pathlib.Path.home() / ".local/state"))
        base = state_home / "obuntu" / "computer-run"
    if os.environ.get("OBUNTU_TESTING") == "1" and str(base.resolve()).startswith("/run/user/"):
        # A test must never write Pilot tasks, HUD state, approval cards or Esc Esc flags where
        # the live shell reads them (see obuntu_testenv.py).
        raise RuntimeError("OBUNTU_TESTING=1 but XDG_RUNTIME_DIR is the real session's: refusing")
    try:
        base.mkdir(parents=True, exist_ok=True)
        os.chmod(base, 0o700)
    except Exception:
        pass
    return base


RUNTIME_DIR = get_runtime_dir()
HUD_STATE_PATH = RUNTIME_DIR / "hud.json"
ACTIVE_FLAG_PATH = RUNTIME_DIR / "active"
ABORT_FLAG_PATH = RUNTIME_DIR / "abort"
PAUSE_FLAG_PATH = RUNTIME_DIR / "pause"
LAST_ESC_PATH = RUNTIME_DIR / "last-esc"
AGENT_TYPING_PATH = RUNTIME_DIR / "agent-typing"  # expiry (ms): Escape events while Pilot types are its own
CONFIRM_REQ_PATH = RUNTIME_DIR / "confirm.req.json"
CONFIRM_RESP_PATH = RUNTIME_DIR / "confirm.resp.json"
CDP_PORT_PATH = RUNTIME_DIR / "cdp-port"
LAST_RUN_PATH = RUNTIME_DIR / "last-run.json"
USER_STATE_DIR = pathlib.Path(os.environ.get("XDG_STATE_HOME", pathlib.Path.home() / ".local/state")) / "obuntu"
COMPUTER_AUDIT_LOG = USER_STATE_DIR / "computer-audit.jsonl"

TERMINAL_CLASSES = (
    "foot", "footclient", "ghostty", "kitty", "alacritty",
    "wezterm", "xterm", "konsole", "gnome-terminal", "org.gnome.terminal",
)


@dataclasses.dataclass
class Rect:
    x: int
    y: int
    w: int
    h: int

    @property
    def cx(self) -> int:
        return self.x + max(1, self.w) // 2

    @property
    def cy(self) -> int:
        return self.y + max(1, self.h) // 2

    @property
    def area(self) -> int:
        return max(0, self.w) * max(0, self.h)

    def to_dict(self) -> dict[str, int]:
        return {"x": self.x, "y": self.y, "w": self.w, "h": self.h, "cx": self.cx, "cy": self.cy}


@dataclasses.dataclass
class UIElement:
    id: str
    role: str
    name: str
    rect: Rect
    source: str = "atspi"  # atspi | cdp | ocr | window
    value: str = ""
    focused: bool = False
    checked: bool | None = None
    sensitive: bool = False
    editable: bool = False
    clickable: bool = True
    score: float = 0.0
    _atspi_node: Any = dataclasses.field(default=None, repr=False, compare=False)
    _atspi_ref: tuple[str, str] | None = dataclasses.field(default=None, repr=False, compare=False)
    _cdp_meta: dict[str, Any] | None = dataclasses.field(default=None, repr=False, compare=False)
    _agentd_ref: str | None = dataclasses.field(default=None, repr=False, compare=False)  # obuntu-agentd element ref

    def to_dict(self) -> dict[str, Any]:
        d: dict[str, Any] = {
            "id": self.id,
            "role": self.role,
            "name": self.name,
            "rect": self.rect.to_dict(),
            "source": self.source,
        }
        if self.value:
            d["value"] = self.value
        if self.focused:
            d["focused"] = True
        if self.checked is not None:
            d["checked"] = self.checked
        if self.sensitive:
            d["sensitive"] = True
        if self.editable:
            d["editable"] = True
        return d


@dataclasses.dataclass
class ScreenState:
    timestamp: float
    monitors: list[dict[str, Any]]
    windows: list[dict[str, Any]]
    active_window: dict[str, Any]
    cursor: tuple[int, int]
    elements: list[UIElement]
    tiers_used: list[str]
    screenshot_path: str = ""
    som_image_path: str = ""
    dhash: str = ""
    clipboard_preview: str = ""      # clipboard TEXT: only when the call asked AND policy allows it
    clipboard_info: str = ""         # what models see by default: "has text" / "empty" / "has an image"...
    browser_tabs: list[dict[str, Any]] = dataclasses.field(default_factory=list)

    def semantic_fingerprint(self) -> str:
        """Stable semantic (AT-SPI + CDP) + active window signature (unaffected by OCR/SoM tier differences)."""
        win = f"{self.active_window.get('address', '')}|{self.active_window.get('class', '')}|{self.active_window.get('title', '')}"
        sem_els = [e for e in self.elements if e.source in ("atspi", "cdp")][:35]
        el_sig = "|".join(f"{e.source}:{e.role}:{e.name[:24]}:{e.value[:16]}:{int(e.focused)}:{e.checked}" for e in sem_els)
        return f"{win}::{hash(el_sig)}"
