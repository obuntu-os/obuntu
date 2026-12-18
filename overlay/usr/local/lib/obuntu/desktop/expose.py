"""Obuntu Exposé & Mission Control settings store, guards, and command dispatch.

Config file: ${XDG_CONFIG_HOME:-$HOME/.config}/obuntu/expose.json

Provides:
- Schema defaults, strict validation, and atomic JSON persistence
- CE+ lock-screen guard (`hyprlock` check, same pattern as `obuntu-menu`)
- Fullscreen suppression guard for macOS-style hot corners
- Quickshell IPC dispatch (`qs -p ... ipc call expose <cmd>`)
- Native `obuntu-form` settings dialog spec & save flow
"""
from __future__ import annotations

import copy
import json
import os
import pathlib
import shutil
import subprocess
import tempfile
from typing import Any, Callable

SHELL_CFG_DEFAULT = "/usr/share/obuntu/quickshell/shell.qml"

CORNERS: tuple[str, ...] = ("topLeft", "topRight", "bottomLeft", "bottomRight")
CORNER_ACTIONS: tuple[str, ...] = ("all", "app", "desktop", "apps", "notifications", "lock", "off")
SCOPE_VALUES: tuple[str, ...] = ("all", "workspace")
BOOL_KEYS: tuple[str, ...] = (
    "livePreviews",
    "workspaceStrip",
    "showCloseButton",
    "disableHotCornersInFullscreen",
)
SETTING_KEYS: tuple[str, ...] = (
    "livePreviews",
    "workspaceStrip",
    "defaultScope",
    "showCloseButton",
    "hotCornerDelayMs",
    "disableHotCornersInFullscreen",
)

DELAY_MIN = 0
DELAY_MAX = 1000

DEFAULTS: dict[str, Any] = {
    "livePreviews": True,
    "workspaceStrip": True,
    "defaultScope": "all",
    "showCloseButton": True,
    "hotCornerDelayMs": 120,
    "disableHotCornersInFullscreen": True,
    "hotCorners": {
        "topLeft": "all",
        "topRight": "off",
        "bottomLeft": "off",
        "bottomRight": "off",
    },
}

CORNER_LABELS: dict[str, str] = {
    "topLeft": "Top-left hot corner",
    "topRight": "Top-right hot corner",
    "bottomLeft": "Bottom-left hot corner",
    "bottomRight": "Bottom-right hot corner",
}

CORNER_ACTION_OPTIONS: list[dict[str, str]] = [
    {"value": "all", "label": "Mission Control (All windows)", "hint": "Open Exposé window overview"},
    {"value": "app", "label": "App Windows", "hint": "Show windows of the active app"},
    {"value": "desktop", "label": "Show Desktop", "hint": "Reveal desktop / toggle windows"},
    {"value": "apps", "label": "All Apps", "hint": "Open the Obuntu app grid"},
    {"value": "notifications", "label": "Notification Centre", "hint": "Open notification history"},
    {"value": "lock", "label": "Lock Screen", "hint": "Lock immediately with hyprlock"},
    {"value": "off", "label": "Off", "hint": "Disabled (no sensor created)"},
]

EXPOSE_MODES: tuple[str, ...] = ("toggle", "all", "app", "close")


def config_home() -> pathlib.Path:
    cfg = os.environ.get("XDG_CONFIG_HOME")
    if cfg:
        return pathlib.Path(cfg)
    return pathlib.Path(os.environ.get("HOME") or os.path.expanduser("~")) / ".config"


def config_path() -> pathlib.Path:
    return config_home() / "obuntu" / "expose.json"


def shell_cfg() -> str:
    user = config_home() / "quickshell" / "obuntu" / "shell.qml"
    return str(user) if user.is_file() else SHELL_CFG_DEFAULT


def default_config() -> dict[str, Any]:
    return copy.deepcopy(DEFAULTS)


def parse_bool(value: Any, *, current: bool | None = None) -> bool:
    if isinstance(value, bool):
        return value
    s = str(value).strip().lower()
    if s == "toggle":
        if current is None:
            raise ValueError("toggle requires a current boolean value")
        return not current
    if s in ("1", "true", "on", "yes", "enable", "enabled"):
        return True
    if s in ("0", "false", "off", "no", "disable", "disabled"):
        return False
    raise ValueError(f"expected true/false, got {value!r}")


def parse_delay_ms(value: Any) -> int:
    if isinstance(value, bool):
        raise ValueError(f"hotCornerDelayMs must be an integer between {DELAY_MIN} and {DELAY_MAX}, got {value!r}")
    if isinstance(value, int):
        n = value
    else:
        s = str(value).strip()
        if not s or (s[0] in "+-" and not s[1:].isdigit()) or (s[0] not in "+-" and not s.isdigit()):
            raise ValueError(f"hotCornerDelayMs must be an integer between {DELAY_MIN} and {DELAY_MAX}, got {value!r}")
        n = int(s)
    if n < DELAY_MIN or n > DELAY_MAX:
        raise ValueError(f"hotCornerDelayMs must be between {DELAY_MIN} and {DELAY_MAX}, got {n}")
    return n


def validate_corner(corner: str) -> str:
    if corner not in CORNERS:
        raise ValueError(f"unknown corner {corner!r} (expected one of: {', '.join(CORNERS)})")
    return corner


def validate_corner_action(action: str) -> str:
    if action not in CORNER_ACTIONS:
        raise ValueError(f"unknown corner action {action!r} (expected one of: {', '.join(CORNER_ACTIONS)})")
    return action


def validate_setting(key: str, value: Any, *, current: dict[str, Any] | None = None) -> Any:
    if key not in SETTING_KEYS:
        raise ValueError(f"unknown setting {key!r} (expected one of: {', '.join(SETTING_KEYS)})")
    if key in BOOL_KEYS:
        cur = bool(current[key]) if (current and key in current) else bool(DEFAULTS[key])
        return parse_bool(value, current=cur)
    if key == "defaultScope":
        s = str(value).strip().lower()
        if s not in SCOPE_VALUES:
            raise ValueError(f"defaultScope must be one of: {', '.join(SCOPE_VALUES)} (got {value!r})")
        return s
    if key == "hotCornerDelayMs":
        return parse_delay_ms(value)
    raise ValueError(f"unknown setting {key!r}")


def normalize_config(raw: Any) -> dict[str, Any]:
    cfg = default_config()
    if not isinstance(raw, dict):
        return cfg
    for key in BOOL_KEYS:
        if key in raw:
            try:
                cfg[key] = parse_bool(raw[key])
            except ValueError:
                pass
    if "defaultScope" in raw:
        val = str(raw["defaultScope"]).strip().lower()
        if val in SCOPE_VALUES:
            cfg["defaultScope"] = val
    if "hotCornerDelayMs" in raw:
        try:
            cfg["hotCornerDelayMs"] = parse_delay_ms(raw["hotCornerDelayMs"])
        except ValueError:
            pass
    raw_corners = raw.get("hotCorners")
    if isinstance(raw_corners, dict):
        for c in CORNERS:
            act = raw_corners.get(c)
            if isinstance(act, str) and act in CORNER_ACTIONS:
                cfg["hotCorners"][c] = act
    return cfg


def load_config(path: pathlib.Path | None = None) -> dict[str, Any]:
    target = path or config_path()
    try:
        data = json.loads(target.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return default_config()
    return normalize_config(data)


def save_config(data: dict[str, Any], path: pathlib.Path | None = None) -> dict[str, Any]:
    target = path or config_path()
    cfg = normalize_config(data)
    target.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=".expose-", suffix=".tmp", dir=str(target.parent))
    tmp_path = pathlib.Path(tmp_name)
    try:
        payload = (json.dumps(cfg, indent=2) + "\n").encode("utf-8")
        with os.fdopen(fd, "wb") as f:
            f.write(payload)
            f.flush()
            os.fsync(f.fileno())
        os.chmod(tmp_path, 0o644)
        os.replace(tmp_path, target)
    except Exception:
        tmp_path.unlink(missing_ok=True)
        raise
    return cfg


def set_setting(key: str, value: Any, path: pathlib.Path | None = None) -> dict[str, Any]:
    cfg = load_config(path)
    cfg[key] = validate_setting(key, value, current=cfg)
    return save_config(cfg, path)


def set_corner(corner: str, action: str, path: pathlib.Path | None = None) -> dict[str, Any]:
    c = validate_corner(corner)
    a = validate_corner_action(action)
    cfg = load_config(path)
    cfg["hotCorners"][c] = a
    return save_config(cfg, path)


def is_session_locked() -> bool:
    """True while hyprlock is running for this user (CE+ lock-screen guard, same as obuntu-menu)."""
    override = os.environ.get("OBUNTU_LOCK_CHECK_CMD", "").strip()
    if override:
        r = subprocess.run(["sh", "-c", override], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False)
        return r.returncode == 0
    if not shutil.which("pgrep"):
        return False
    r = subprocess.run(
        ["pgrep", "-u", str(os.getuid()), "-x", "hyprlock"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        check=False,
    )
    return r.returncode == 0


def is_active_window_fullscreen(hypr_fn: Callable[[], dict[str, Any] | None] | None = None) -> bool:
    """True when Hyprland's active window is currently fullscreen."""
    if hypr_fn is not None:
        win = hypr_fn()
    else:
        if not shutil.which("hyprctl"):
            return False
        try:
            r = subprocess.run(["hyprctl", "-j", "activewindow"], capture_output=True, text=True, timeout=2, check=False)
            win = json.loads(r.stdout or "null") if r.returncode == 0 else None
        except (OSError, ValueError, subprocess.TimeoutExpired):
            return False
    if not isinstance(win, dict):
        return False
    fs = win.get("fullscreen", 0)
    fs_client = win.get("fullscreenClient", 0)
    return bool(fs) or bool(fs_client)


def _default_run(cmd: list[str], *, detach: bool = False) -> subprocess.CompletedProcess[str]:
    try:
        if detach:
            subprocess.Popen(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
            return subprocess.CompletedProcess(cmd, 0, "", "")
        return subprocess.run(cmd, capture_output=True, text=True, timeout=5, check=False)
    except FileNotFoundError:
        return subprocess.CompletedProcess(cmd, 127, "", f"{cmd[0]} not found")
    except subprocess.TimeoutExpired:
        return subprocess.CompletedProcess(cmd, 124, "", "timeout")


def qs_ipc(
    method: str,
    *args: str,
    runner: Callable[..., subprocess.CompletedProcess[str]] | None = None,
) -> subprocess.CompletedProcess[str]:
    cmd = ["qs", "-p", shell_cfg(), "ipc", "call", "expose", method, *args]
    fn = runner or _default_run
    return fn(cmd)


def reload_shell(runner: Callable[..., subprocess.CompletedProcess[str]] | None = None) -> None:
    if runner is None and (not os.environ.get("WAYLAND_DISPLAY") or not shutil.which("qs")):
        return
    qs_ipc("reload", runner=runner)


def query_live_state(
    cfg: dict[str, Any] | None = None,
    *,
    runner: Callable[..., subprocess.CompletedProcess[str]] | None = None,
) -> dict[str, Any]:
    config = cfg if cfg is not None else load_config()
    fallback = {
        "active": False,
        "mode": "closed",
        "scope": config["defaultScope"],
        "windowCount": 0,
    }
    if runner is None and (not os.environ.get("WAYLAND_DISPLAY") or not shutil.which("qs")):
        return fallback
    r = qs_ipc("status", runner=runner)
    if r.returncode != 0 or not r.stdout.strip():
        return fallback
    raw = r.stdout.strip()
    try:
        parsed = json.loads(raw)
        if isinstance(parsed, str):
            parsed = json.loads(parsed)
        if isinstance(parsed, dict):
            return {
                "active": bool(parsed.get("active", False)),
                "mode": str(parsed.get("mode", "closed")),
                "scope": str(parsed.get("scope", config["defaultScope"])),
                "windowCount": int(parsed.get("windowCount", 0) or 0),
            }
    except (ValueError, TypeError):
        pass
    return fallback


def dispatch_mode(
    mode: str,
    *,
    lock_check: Callable[[], bool] | None = None,
    runner: Callable[..., subprocess.CompletedProcess[str]] | None = None,
) -> dict[str, Any]:
    if mode not in EXPOSE_MODES:
        raise ValueError(f"unknown mode {mode!r} (expected one of: {', '.join(EXPOSE_MODES)})")
    is_locked = lock_check if lock_check is not None else is_session_locked
    if mode != "close" and is_locked():
        return {"dispatched": False, "reason": "locked", "mode": mode, "returncode": 0}
    r = qs_ipc(mode, runner=runner)
    return {
        "dispatched": r.returncode == 0,
        "reason": "ok" if r.returncode == 0 else (r.stderr.strip() or f"exit {r.returncode}"),
        "mode": mode,
        "returncode": r.returncode,
    }


def corner_command(action: str) -> list[str] | None:
    if action == "off":
        return None
    if action == "all":
        return ["qs", "-p", shell_cfg(), "ipc", "call", "expose", "all"]
    if action == "app":
        return ["qs", "-p", shell_cfg(), "ipc", "call", "expose", "app"]
    if action == "desktop":
        return ["obuntu-window", "desktop"]
    if action == "apps":
        return ["obuntu-menu", "grid"]
    if action == "notifications":
        return ["obuntu-notify-ctl", "center"]
    if action == "lock":
        return [
            "sh",
            "-c",
            '[ -f "${XDG_RUNTIME_DIR:-/run/user/$(id -u)}/obuntu/computer/active" ] && '
            "obuntu-computer-esc --stop 2>/dev/null || true; exec hyprlock",
        ]
    raise ValueError(f"unknown corner action {action!r}")


def trigger_corner(
    corner: str,
    *,
    path: pathlib.Path | None = None,
    lock_check: Callable[[], bool] | None = None,
    fullscreen_check: Callable[[], bool] | None = None,
    runner: Callable[..., subprocess.CompletedProcess[str]] | None = None,
) -> dict[str, Any]:
    c = validate_corner(corner)
    cfg = load_config(path)
    action = cfg["hotCorners"][c]
    if action == "off":
        return {"triggered": False, "reason": "off", "corner": c, "action": action}

    is_locked = lock_check if lock_check is not None else is_session_locked
    if is_locked():
        return {"triggered": False, "reason": "locked", "corner": c, "action": action}

    if cfg.get("disableHotCornersInFullscreen", True):
        is_fs = fullscreen_check if fullscreen_check is not None else is_active_window_fullscreen
        if is_fs():
            return {"triggered": False, "reason": "fullscreen", "corner": c, "action": action}

    cmd = corner_command(action)
    if not cmd:
        return {"triggered": False, "reason": "off", "corner": c, "action": action}

    fn = runner or (lambda argv: _default_run(argv, detach=(action in ("desktop", "apps", "notifications", "lock"))))
    r = fn(cmd)
    return {
        "triggered": r.returncode == 0,
        "reason": "ok" if r.returncode == 0 else (r.stderr.strip() or f"exit {r.returncode}"),
        "corner": c,
        "action": action,
        "command": cmd,
        "returncode": r.returncode,
    }


def status_payload(
    *,
    path: pathlib.Path | None = None,
    lock_check: Callable[[], bool] | None = None,
    runner: Callable[..., subprocess.CompletedProcess[str]] | None = None,
) -> dict[str, Any]:
    target = path or config_path()
    cfg = load_config(target)
    live = query_live_state(cfg, runner=runner)
    is_locked = lock_check if lock_check is not None else is_session_locked
    return {
        "active": live["active"],
        "mode": live["mode"],
        "scope": live["scope"],
        "windowCount": live["windowCount"],
        "locked": is_locked(),
        "configPath": str(target),
        "config": cfg,
    }


def format_status(payload: dict[str, Any]) -> str:
    cfg = payload["config"]
    corners = cfg["hotCorners"]
    state = f"open ({payload['mode']}, scope={payload['scope']})" if payload["active"] else "closed"
    lines = [
        f"Exposé: {state}",
        f"  livePreviews:                  {'on' if cfg['livePreviews'] else 'off'}",
        f"  workspaceStrip:                {'on' if cfg['workspaceStrip'] else 'off'}",
        f"  defaultScope:                  {cfg['defaultScope']}",
        f"  showCloseButton:               {'on' if cfg['showCloseButton'] else 'off'}",
        f"  hotCornerDelayMs:              {cfg['hotCornerDelayMs']} ms",
        f"  disableHotCornersInFullscreen: {'on' if cfg['disableHotCornersInFullscreen'] else 'off'}",
        "Hot corners:",
        f"  topLeft:     {corners['topLeft']}",
        f"  topRight:    {corners['topRight']}",
        f"  bottomLeft:  {corners['bottomLeft']}",
        f"  bottomRight: {corners['bottomRight']}",
    ]
    return "\n".join(lines)


def build_settings_form_spec(cfg: dict[str, Any]) -> dict[str, Any]:
    corners = cfg["hotCorners"]
    fields: list[dict[str, Any]] = [
        {
            "id": "livePreviews",
            "type": "toggle",
            "label": "Live window previews",
            "value": bool(cfg["livePreviews"]),
            "help": "Show live thumbnails (sensitive password windows are always blurred)",
        },
        {
            "id": "workspaceStrip",
            "type": "toggle",
            "label": "Workspace strip",
            "value": bool(cfg["workspaceStrip"]),
            "help": "Show workspaces along the top with drag-and-drop and + new workspace",
        },
        {
            "id": "defaultScope",
            "type": "choice",
            "label": "Default scope",
            "value": cfg["defaultScope"],
            "options": [
                {"value": "all", "label": "All windows", "hint": "Show windows from every workspace"},
                {"value": "workspace", "label": "Current workspace", "hint": "Show windows on the active workspace only"},
            ],
        },
        {
            "id": "showCloseButton",
            "type": "toggle",
            "label": "Show close button on cards",
            "value": bool(cfg["showCloseButton"]),
            "help": "Hovering a window card shows an ✕ close button (middle-click and Shift+Q always work)",
        },
        {
            "id": "hotCornerDelayMs",
            "type": "number",
            "label": "Hot corner dwell delay (ms)",
            "value": str(cfg["hotCornerDelayMs"]),
            "placeholder": "120",
            "help": "0 to 1000 ms before a corner triggers (prevents accidental edge grazing)",
        },
        {
            "id": "disableHotCornersInFullscreen",
            "type": "toggle",
            "label": "Disable hot corners in fullscreen",
            "value": bool(cfg["disableHotCornersInFullscreen"]),
            "help": "Suppresses hot corners during games, videos, and presentations",
        },
    ]
    for c in CORNERS:
        fields.append(
            {
                "id": f"corner_{c}",
                "type": "choice",
                "label": CORNER_LABELS[c],
                "value": corners[c],
                "options": CORNER_ACTION_OPTIONS,
            }
        )
    return {
        "title": "Exposé & Hot Corners",
        "text": "Configure Obuntu Mission Control window overview and macOS-style hot corners.",
        "ok": "Save",
        "cancel": "Cancel",
        "quick_pick": False,
        "fields": fields,
    }


def apply_settings_form_values(values: dict[str, Any], path: pathlib.Path | None = None) -> dict[str, Any]:
    cfg = load_config(path)
    for key in SETTING_KEYS:
        if key in values:
            cfg[key] = validate_setting(key, values[key], current=cfg)
    for c in CORNERS:
        fk = f"corner_{c}"
        if fk in values:
            cfg["hotCorners"][c] = validate_corner_action(str(values[fk]))
    return save_config(cfg, path)
