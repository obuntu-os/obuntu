#!/usr/bin/env python3
"""Virtual Hyprland display shaped for a phone screen.

Creates a dedicated headless output sized and scaled to match a phone (portrait,
compact portrait, landscape, or custom WxH@scale) placed to the right of all
physical monitors, and removes it cleanly when finished without stranding windows.
"""
from __future__ import annotations

import datetime
import json
import os
import pathlib
import re
import subprocess
from typing import Any, Callable

OUTPUT_PREFIX = "HEADLESS-OBUNTU-PHONE"
PRESETS: dict[str, tuple[int, int, float, int]] = {
    "portrait": (1080, 2400, 2.0, 60),
    "compact": (720, 1600, 1.5, 60),
    "landscape": (2400, 1080, 2.0, 60),
}
MIN_SIDE, MAX_SIDE = 360, 3840
MIN_SCALE, MAX_SCALE = 0.75, 4.0
MIN_HZ, MAX_HZ = 30, 120


def state_file() -> pathlib.Path:
    rt = os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"
    return pathlib.Path(rt) / "obuntu" / "phone-virtual-display.json"


def normalise_mode(
    *,
    preset: str | None = None,
    width: int | None = None,
    height: int | None = None,
    scale: float | None = None,
    refresh: int | None = None,
) -> dict[str, Any]:
    if preset:
        p = preset.strip().lower()
        if p not in PRESETS:
            raise ValueError(f"Unknown preset {preset!r}. Choose one of: {', '.join(PRESETS)}")
        pw, ph, ps, phz = PRESETS[p]
    else:
        pw, ph, ps, phz = PRESETS["portrait"]

    w = int(width if width is not None else pw)
    h = int(height if height is not None else ph)
    sc = round(float(scale if scale is not None else ps), 2)
    hz = int(refresh if refresh is not None else phz)

    if not (MIN_SIDE <= w <= MAX_SIDE) or not (MIN_SIDE <= h <= MAX_SIDE):
        raise ValueError(f"Width and height must be between {MIN_SIDE} and {MAX_SIDE} pixels.")
    if not (MIN_SCALE <= sc <= MAX_SCALE):
        raise ValueError(f"Scale must be between {MIN_SCALE} and {MAX_SCALE}.")
    if not (MIN_HZ <= hz <= MAX_HZ):
        raise ValueError(f"Refresh rate must be between {MIN_HZ} and {MAX_HZ} Hz.")

    # Even dimensions keep H.264 / NV12 / YUV420 hardware encoders happy.
    w = (w // 2) * 2
    h = (h // 2) * 2
    return {"width": w, "height": h, "scale": sc, "refresh": hz, "preset": preset or "custom"}


def _hyprctl(*args: str, timeout: float = 6.0) -> tuple[int, str, str]:
    try:
        r = subprocess.run(["hyprctl", *args], capture_output=True, text=True, errors="replace", timeout=timeout, stdin=subprocess.DEVNULL)
        return r.returncode, r.stdout.strip(), r.stderr.strip()
    except (OSError, subprocess.SubprocessError) as e:
        return -1, "", str(e)


def list_monitors(ctl: Callable[..., tuple[int, str, str]] = _hyprctl) -> list[dict[str, Any]]:
    rc, out, _ = ctl("-j", "monitors", "all")
    if rc != 0 or not out:
        return []
    try:
        data = json.loads(out)
        return [m for m in data if isinstance(m, dict)] if isinstance(data, list) else []
    except ValueError:
        return []


def compute_position(monitors: list[dict[str, Any]]) -> tuple[int, int]:
    """Place the phone virtual screen cleanly to the right of all physical monitors."""
    right_edge = 0
    for m in monitors:
        name = str(m.get("name", ""))
        if name.startswith(OUTPUT_PREFIX) or m.get("disabled"):
            continue
        x = int(m.get("x") or 0)
        sc = float(m.get("scale") or 1.0) or 1.0
        turned = int(m.get("transform") or 0) % 2 == 1
        lw = int(round((int(m.get("height") or 0) if turned else int(m.get("width") or 0)) / sc))
        right_edge = max(right_edge, x + lw)
    return right_edge, 0


def _read_state(sf: pathlib.Path | None = None) -> dict[str, Any] | None:
    p = sf or state_file()
    if not p.is_file():
        return None
    try:
        d = json.loads(p.read_text(encoding="utf-8"))
        return d if isinstance(d, dict) and str(d.get("name", "")).startswith(OUTPUT_PREFIX) else None
    except (OSError, ValueError):
        return None


def _write_state(data: dict[str, Any] | None, sf: pathlib.Path | None = None) -> None:
    p = sf or state_file()
    if data is None:
        p.unlink(missing_ok=True)
        return
    p.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    p.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")


def active_phone_display(
    ctl: Callable[..., tuple[int, str, str]] = _hyprctl,
    sf: pathlib.Path | None = None,
) -> dict[str, Any] | None:
    mons = list_monitors(ctl)
    live = {str(m.get("name", "")): m for m in mons if not m.get("disabled")}
    saved = _read_state(sf)
    if saved and saved["name"] in live:
        m = live[saved["name"]]
        return {
            **saved,
            "active": True,
            "x": int(m.get("x") or 0),
            "y": int(m.get("y") or 0),
            "width": int(m.get("width") or saved["width"]),
            "height": int(m.get("height") or saved["height"]),
            "scale": float(m.get("scale") or saved["scale"]),
        }
    # Also detect a live headless phone display if the state file was cleared.
    for name, m in live.items():
        if name.startswith(OUTPUT_PREFIX):
            return {
                "name": name,
                "active": True,
                "x": int(m.get("x") or 0),
                "y": int(m.get("y") or 0),
                "width": int(m.get("width") or 0),
                "height": int(m.get("height") or 0),
                "scale": float(m.get("scale") or 1.0),
            }
    if saved:
        _write_state(None, sf)
    return None


def create_phone_display(
    *,
    preset: str | None = None,
    width: int | None = None,
    height: int | None = None,
    scale: float | None = None,
    refresh: int | None = None,
    ctl: Callable[..., tuple[int, str, str]] = _hyprctl,
    sf: pathlib.Path | None = None,
) -> dict[str, Any]:
    """Create (or reconfigure) the phone-shaped virtual Hyprland output."""
    mode = normalise_mode(preset=preset, width=width, height=height, scale=scale, refresh=refresh)
    mons = list_monitors(ctl)
    existing = next((str(m["name"]) for m in mons if str(m.get("name", "")).startswith(OUTPUT_PREFIX)), None)
    name = existing or f"{OUTPUT_PREFIX}-1"
    if not existing:
        rc, out, err = ctl("output", "create", "headless", name)
        if rc != 0:
            raise RuntimeError(f"Could not create virtual display: {err or out or 'hyprctl failed'}")
        mons = list_monitors(ctl)
        # Some Hyprland builds auto-name HEADLESS-N when custom name isn't accepted; detect the new headless output.
        if not any(str(m.get("name", "")) == name for m in mons):
            hl = [str(m["name"]) for m in mons if str(m.get("name", "")).startswith("HEADLESS-")]
            if hl:
                name = hl[-1]

    pos_x, pos_y = compute_position(mons)
    rule = f"{name},{mode['width']}x{mode['height']}@{mode['refresh']},{pos_x}x{pos_y},{mode['scale']}"
    rc, out, err = ctl("keyword", "monitor", rule)
    if rc != 0:
        if not existing:
            ctl("output", "remove", name)
        raise RuntimeError(f"Could not configure virtual display ({rule}): {err or out}")

    info = {
        "name": name,
        "active": True,
        "width": mode["width"],
        "height": mode["height"],
        "scale": mode["scale"],
        "refresh": mode["refresh"],
        "preset": mode["preset"],
        "x": pos_x,
        "y": pos_y,
        "created_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
    }
    _write_state(info, sf)
    return info


def remove_phone_display(
    name: str | None = None,
    *,
    ctl: Callable[..., tuple[int, str, str]] = _hyprctl,
    sf: pathlib.Path | None = None,
) -> bool:
    """Move any windows off the virtual phone display to the primary monitor, then remove it."""
    saved = _read_state(sf)
    target = name or (saved["name"] if saved else None)
    mons = list_monitors(ctl)
    if not target:
        target = next((str(m["name"]) for m in mons if str(m.get("name", "")).startswith(OUTPUT_PREFIX)), None)
    if not target or not re.fullmatch(r"HEADLESS-[A-Za-z0-9_-]{1,40}", target):
        _write_state(None, sf)
        return False

    # Move any workspaces hosted on the virtual display to the first physical monitor so no window is stranded.
    primary = next((str(m["name"]) for m in mons if str(m.get("name", "")) != target and not m.get("disabled")), None)
    if primary:
        rc_ws, out_ws, _ = ctl("-j", "workspaces")
        if rc_ws == 0 and out_ws:
            try:
                for ws in json.loads(out_ws):
                    if isinstance(ws, dict) and ws.get("monitor") == target and ws.get("id"):
                        ctl("dispatch", "moveworkspacetomonitor", str(ws["id"]), primary)
            except ValueError:
                pass

    rc, _, _ = ctl("output", "remove", target)
    _write_state(None, sf)
    return rc == 0
