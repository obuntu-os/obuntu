"""
Tiered Hybrid Desktop Perception & Deterministic Grounding Engine for Obuntu.

Designed specifically so small/local/text-only AI models (3B-14B Ollama, coding models,
budget APIs) control any Linux desktop app with frontier-level accuracy:
  - Tier 0: Direct Hyprland UNIX socket IPC (~0.5ms, zero forks)
  - Tier 1: Linux AT-SPI2 semantic accessibility tree (strict timeout, drops Quickshell PID,
    never falls back to unrelated background apps, skips MANAGES_DESCENDANTS/DEFUNCT)
  - Tier 2: Dark-theme-aware Local Tesseract TSV OCR (auto-inverts dark themes, 2x upscale,
    blacks out password-field rects before OCR, merges words into clickable phrases)
  - Tier 3: Set-of-Mark (SoM) annotated screenshot + A1..H6 grid + 64-bit dHash diffing
  - All transient PNGs live inside 0700 $XDG_RUNTIME_DIR/obuntu/computer/ with clean FD closing!
"""
from __future__ import annotations

import base64
import difflib
import io
import json
import os
import pathlib
import re
import shutil
import subprocess
import tempfile
import threading
import time
from typing import Any, Callable

from . import Rect, ScreenState, UIElement, get_runtime_dir, waypilot_bin
from .hypr_ipc import hypr_request

from ai import providers as ap

INTERACTIVE_ROLES = {
    "push button", "toggle button", "radio button", "check box",
    "menu item", "check menu item", "radio menu item", "menu", "menu bar",
    "link", "text", "entry", "password text", "spin button", "combo box",
    "page tab", "list item", "table cell", "tree item", "slider", "icon",
    "document web", "terminal", "switch", "tab", "button",
}

ROLE_SHORT = {
    "push button": "button",
    "toggle button": "toggle",
    "radio button": "radio",
    "check box": "checkbox",
    "menu item": "menuitem",
    "check menu item": "menuitem",
    "radio menu item": "menuitem",
    "password text": "password",
    "entry": "textbox",
    "text": "textbox",
    "spin button": "number",
    "combo box": "dropdown",
    "page tab": "tab",
    "list item": "listitem",
    "tree item": "treeitem",
    "table cell": "cell",
    "heading": "heading",
    "label": "label",
    "link": "link",
    "static": "text",
    "paragraph": "text",
}

EDITABLE_ROLES = {"text", "entry", "password text", "spin button", "combo box", "textbox", "password"}


def _new_temp_png(prefix: str) -> str:
    fd, path = tempfile.mkstemp(prefix=prefix, suffix=".png", dir=str(get_runtime_dir()))
    os.close(fd)
    return path


def _quickshell_pids() -> set[int]:
    """Returns PIDs of Quickshell so AT-SPI perception NEVER exposes HUD / confirm buttons to AI."""
    pids: set[int] = set()
    try:
        for p in pathlib.Path("/proc").iterdir():
            if not p.name.isdigit():
                continue
            try:
                if (p / "comm").read_text().strip() == "quickshell":
                    pids.add(int(p.name))
            except Exception:
                pass
    except Exception:
        pass
    return pids


def compact_monitors(monitors: Any) -> list[dict[str, Any]]:
    """Hyprland `j/monitors` -> logical-pixel monitor rects (rotation and scale applied)."""
    compact_mons = []
    for m in monitors if isinstance(monitors, list) else []:
        scale = float(m.get("scale", 1.0) or 1.0)
        raw_w = int(m.get("width", 1920))
        raw_h = int(m.get("height", 1080))
        if int(m.get("transform", 0) or 0) in (1, 3, 5, 7):
            raw_w, raw_h = raw_h, raw_w
        compact_mons.append({
            "name": m.get("name", ""),
            "x": int(m.get("x", 0)),
            "y": int(m.get("y", 0)),
            "w": int(round(raw_w / scale)),
            "h": int(round(raw_h / scale)),
            "scale": scale,
            "focused": bool(m.get("focused", False)),
            "workspace": str((m.get("activeWorkspace") or {}).get("name", "")),   # what is on this monitor now
        })
    return compact_mons


def compact_client(c: dict[str, Any], active_addr: str = "") -> dict[str, Any]:
    """One Hyprland client (from `j/clients`) in the shape the rest of Pilot uses."""
    at = c.get("at") or [0, 0]
    sz = c.get("size") or [0, 0]
    ws = c.get("workspace") or {}
    return {
        "address": c.get("address", ""),
        "class": c.get("class", ""),
        "title": c.get("title", ""),
        "pid": int(c.get("pid", 0) or 0),
        "workspace": ws.get("name", str(ws.get("id", ""))),
        "x": int(at[0]),
        "y": int(at[1]),
        "w": int(sz[0]),
        "h": int(sz[1]),
        "focused": bool(c.get("address") and c.get("address") == active_addr),
    }


def compact_active(active: Any) -> dict[str, Any]:
    """Hyprland `j/activewindow` -> the active-window dict ({} when nothing is focused)."""
    if not isinstance(active, dict) or not active:
        return {}
    at = active.get("at") or [0, 0]
    sz = active.get("size") or [0, 0]
    return {
        "address": active.get("address", ""),
        "class": active.get("class", ""),
        "title": active.get("title", ""),
        "pid": int(active.get("pid", 0) or 0),
        "workspace": (active.get("workspace") or {}).get("name", ""),
        "x": int(at[0]),
        "y": int(at[1]),
        "w": int(sz[0]),
        "h": int(sz[1]),
    }


def _agentd_snapshot(
    *, elements: bool, max_elements: int = 65, redact_pii: bool = True,
) -> tuple[tuple[list[dict[str, Any]], list[dict[str, Any]], dict[str, Any], tuple[int, int]], list[UIElement] | None] | None:
    """The Hyprland context (and, with elements=True, the focused window's AT-SPI elements in global
    coordinates) from obuntu-agentd's live model when the agent layer is on; None means use the
    direct path (daemon off, unreachable or answering an error)."""
    try:
        from . import agentd_client
        if not agentd_client.available():
            return None
        d = agentd_client.call("snapshot", elements=elements, max_elements=max_elements,
                               redact=redact_pii, timeout=2.5 if elements else 0.5)
        if not d.get("ok"):
            return None
        cur = d.get("cursor") or [0, 0]
        active = dict(d.get("active") or {})
        if isinstance(d.get("settled_ms"), (int, float)):
            active["_settled_ms"] = int(d["settled_ms"])   # popped by observe_desktop
        ctx = (d.get("monitors") or [], d.get("windows") or [], active, (int(cur[0]), int(cur[1])))
        els = [agentd_client.element_from_wire(e) for e in d.get("elements") or []] if elements else None
        return ctx, els
    except Exception:
        return None


def get_hyprland_context() -> tuple[list[dict[str, Any]], list[dict[str, Any]], dict[str, Any], tuple[int, int]]:
    via_daemon = _agentd_snapshot(elements=False)
    if via_daemon is not None:
        ctx = via_daemon[0]
        ctx[2].pop("_settled_ms", None)
        return ctx
    monitors = hypr_request("monitors", as_json=True) or []
    clients = hypr_request("clients", as_json=True) or []
    active = hypr_request("activewindow", as_json=True) or {}
    cpos = hypr_request("cursorpos", as_json=True) or {}
    cursor = (int(cpos.get("x", 0)), int(cpos.get("y", 0))) if isinstance(cpos, dict) else (0, 0)
    active_addr = active.get("address", "") if isinstance(active, dict) else ""
    compact_wins = [compact_client(c, active_addr) for c in (clients if isinstance(clients, list) else [])]
    return compact_monitors(monitors), compact_wins, compact_active(active), cursor


def focused_monitor_rect(monitors: list[dict[str, Any]]) -> Rect:
    for m in monitors:
        if m.get("focused"):
            return Rect(m["x"], m["y"], m["w"], m["h"])
    if monitors:
        m = monitors[0]
        return Rect(m["x"], m["y"], m["w"], m["h"])
    return Rect(0, 0, 1920, 1080)


def _rect_iou(a: Rect, b: Rect) -> float:
    x1 = max(a.x, b.x)
    y1 = max(a.y, b.y)
    x2 = min(a.x + a.w, b.x + b.w)
    y2 = min(a.y + a.h, b.y + b.h)
    inter = max(0, x2 - x1) * max(0, y2 - y1)
    if inter <= 0:
        return 0.0
    union = a.area + b.area - inter
    return inter / max(1, union)


# ---------------------------------------------------------------------------
# Tier 1: Linux AT-SPI2 Semantic Accessibility Tree
# ---------------------------------------------------------------------------

def _collect_atspi_rust(
    active_window: dict[str, Any],
    *,
    max_elements: int = 70,
    budget_s: float = 1.0,
    redact_pii: bool = True,
) -> list[UIElement] | None:
    wp = waypilot_bin()
    if not wp:
        return None
    cmd = [
        wp, "atspi-walk",
        "--pid", str(int(active_window.get("pid", 0) or 0)),
        "--class", str(active_window.get("class", "")),
        "--title", str(active_window.get("title", "")),
        "--win-x", str(int(active_window.get("x", 0) or 0)),
        "--win-y", str(int(active_window.get("y", 0) or 0)),
        "--win-w", str(int(active_window.get("w", 0) or 0)),
        "--win-h", str(int(active_window.get("h", 0) or 0)),
        "--max-elements", str(max_elements),
        "--budget-ms", str(int(max(0.15, budget_s) * 1000)),
    ]
    try:
        r = subprocess.run(cmd, capture_output=True, text=True, timeout=max(1.5, budget_s + 0.8))
        if r.returncode != 0:
            return None
        raw = json.loads(r.stdout or "[]")
        if not isinstance(raw, list):
            return None
    except Exception:
        return None

    out: list[UIElement] = []
    for item in raw:
        if not isinstance(item, dict):
            continue
        rc = item.get("rect") or {}
        sens = bool(item.get("sensitive", False))
        name = str(item.get("name", ""))
        val = str(item.get("value", ""))
        if redact_pii:
            name = ap.redact_text(name)[:90]
            if val and not sens:
                val = ap.redact_text(val)[:90]
        bus = str(item.get("bus_name", ""))
        opath = str(item.get("object_path", ""))
        out.append(UIElement(
            id=str(item.get("id", f"e{len(out) + 1}")),
            role=str(item.get("role", "widget")),
            name=name or str(item.get("role", "widget")),
            rect=Rect(int(rc.get("x", 0)), int(rc.get("y", 0)), int(rc.get("w", 0)), int(rc.get("h", 0))),
            source="atspi",
            value=val[:90],
            focused=bool(item.get("focused", False)),
            checked=item.get("checked"),
            sensitive=sens,
            editable=bool(item.get("editable", False)),
            clickable=bool(item.get("clickable", True)),
            score=float(item.get("score", 1.0)),
            _atspi_ref=(bus, opath) if (bus and opath) else None,
        ))
    return out


MAX_TABS = 6   # tabs listed for the model; the rest would push the page itself off the list


def _thin_tabs(els: list[UIElement], win: dict[str, Any], keep: int = MAX_TABS) -> list[UIElement]:
    """With many tabs open, keep the active one and a few others with names of their own, and drop the rest along with
    their close buttons. 40 open tabs once took 40 of the 45 places in the model's list."""
    tabs = [e for e in els if (e.role or "").lower() in ("tab", "page tab")]
    if len(tabs) <= keep:
        return els
    title = str(win.get("title") or "")
    active = next((t for t in reversed(tabs) if t.focused or (len(t.name) > 2 and title.startswith(t.name))), None)
    seen: set[str] = set()
    kept: list[UIElement] = [active] if active is not None else []
    for t in sorted(tabs, key=lambda t: t is not active):
        if len(kept) >= keep:
            break
        if t is not active and t.name not in seen:
            kept.append(t)
        seen.add(t.name)
    gone = [t for t in tabs if not any(t is k for k in kept)]
    out = []
    for e in els:
        if any(e is t for t in gone):
            continue
        inside = any(t.rect.x <= e.rect.cx < t.rect.x + t.rect.w and t.rect.y <= e.rect.cy < t.rect.y + t.rect.h
                     and e.rect.w * e.rect.h < t.rect.w * t.rect.h for t in gone)
        if not inside:
            out.append(e)
    return out


def collect_atspi_elements(
    active_window: dict[str, Any],
    *,
    max_elements: int = 70,
    budget_s: float = 1.0,
    redact_pii: bool = True,
) -> list[UIElement]:
    """The window's accessibility elements in reading order, at most `max_elements`. The walk itself looks further, so
    that thinning out a long row of tabs leaves room for the page."""
    els = _walk_atspi_elements(active_window, max_elements=min(200, max_elements * 3), budget_s=budget_s, redact_pii=redact_pii)
    els = _thin_tabs(els, active_window)
    if len(els) > max_elements:
        els = sorted(els, key=lambda e: (-e.score, e.rect.y, e.rect.x))[:max_elements]
        els.sort(key=lambda e: (e.rect.y // 24, e.rect.x))
    for i, e in enumerate(els, 1):
        e.id = f"e{i}"
    return els


def _walk_atspi_elements(
    active_window: dict[str, Any],
    *,
    max_elements: int = 70,
    budget_s: float = 1.0,
    redact_pii: bool = True,
) -> list[UIElement]:
    rust_els = _collect_atspi_rust(
        active_window,
        max_elements=max_elements,
        budget_s=budget_s,
        redact_pii=redact_pii,
    )
    if rust_els is not None:
        return fix_device_px(rust_els, active_window)

    try:
        import gi  # type: ignore
        gi.require_version("Atspi", "2.0")
        from gi.repository import Atspi  # type: ignore
        Atspi.set_timeout(400, 2000)
    except Exception:
        return []

    deadline = time.monotonic() + budget_s
    target_pid = int(active_window.get("pid", 0) or 0)
    target_title = str(active_window.get("title", "")).lower()
    target_class = str(active_window.get("class", "")).lower()
    qs_pids = _quickshell_pids()

    win_rect = None
    if active_window.get("w", 0) > 20 and active_window.get("h", 0) > 20:
        win_rect = Rect(active_window["x"], active_window["y"], active_window["w"], active_window["h"])

    try:
        desktop = Atspi.get_desktop(0)
        if desktop is None:
            return []
        app_count = desktop.get_child_count()
    except Exception:
        return []

    apps = []
    for i in range(app_count):
        if time.monotonic() > deadline:
            break
        try:
            app = desktop.get_child_at_index(i)
            if app is None:
                continue
            pid = 0
            try:
                pid = app.get_process_id()
            except Exception:
                pass
            # Security invariant: NEVER expose Quickshell HUD / confirmation buttons to the agent!
            if pid and pid in qs_pids:
                continue
            name = (app.get_name() or "").lower()
            if "quickshell" in name:
                continue
            prio = 0
            if target_pid and pid == target_pid:
                prio = 3
            elif target_class and (target_class in name or name in target_class):
                prio = 2
            elif target_title and name and name in target_title:
                prio = 1
            if prio > 0:
                apps.append((prio, app))
        except Exception:
            continue

    if not apps:
        # Never walk unrelated background apps and fabricate active-window coordinates — let Tier 2 OCR handle it!
        return []

    apps.sort(key=lambda t: t[0], reverse=True)
    top_apps = [a for _, a in apps[:2]]

    found: list[UIElement] = []
    visited = 0
    max_nodes = 1200

    def walk(node: Any, depth: int) -> None:
        nonlocal visited
        if visited >= max_nodes or len(found) >= max_elements * 2 or depth > 18 or time.monotonic() > deadline:
            return
        visited += 1
        try:
            states = node.get_state_set()
            if states is not None:
                if states.contains(Atspi.StateType.DEFUNCT):
                    return
                if depth > 1 and not (states.contains(Atspi.StateType.SHOWING) and states.contains(Atspi.StateType.VISIBLE)):
                    return
                if states.contains(Atspi.StateType.MANAGES_DESCENDANTS):
                    return

            role_raw = (node.get_role_name() or "").lower()
            name = (node.get_name() or "").strip()
            desc = ""
            try:
                desc = (node.get_description() or "").strip()
            except Exception:
                pass
            label = name or desc

            focused = bool(states and states.contains(Atspi.StateType.FOCUSED))
            checked = None
            if states and states.contains(Atspi.StateType.CHECKABLE):
                checked = bool(states.contains(Atspi.StateType.CHECKED))
            editable = role_raw in EDITABLE_ROLES or bool(states and states.contains(Atspi.StateType.EDITABLE))
            sensitive = role_raw == "password text"

            is_interactive = role_raw in INTERACTIVE_ROLES or editable or focused
            is_useful_text = role_raw in ("heading", "label", "static", "paragraph") and bool(label) and len(label) <= 90

            if is_interactive or is_useful_text:
                rect = None
                try:
                    comp = node.get_component_iface()
                    if comp is not None:
                        ext = comp.get_extents(Atspi.CoordType.WINDOW)
                        if ext.width > 3 and ext.height > 3:
                            rx, ry, rw, rh = int(ext.x), int(ext.y), int(ext.width), int(ext.height)
                            if win_rect:
                                rx += win_rect.x
                                ry += win_rect.y
                            rect = Rect(rx, ry, rw, rh)
                        else:
                            ext_s = comp.get_extents(Atspi.CoordType.SCREEN)
                            if ext_s.width > 3 and ext_s.height > 3 and ext_s.x > -5000 and ext_s.y > -5000:
                                rect = Rect(int(ext_s.x), int(ext_s.y), int(ext_s.width), int(ext_s.height))
                except Exception:
                    pass

                if rect is not None and (label or editable):
                    val = ""
                    if sensitive:
                        val = "<HIDDEN_PASSWORD>"
                    elif editable:
                        try:
                            ti = node.get_text_iface()
                            if ti is not None:
                                nchars = min(ti.get_character_count(), 120)
                                if nchars > 0:
                                    raw_val = ti.get_text(0, nchars)
                                    val = ap.redact_text(raw_val) if redact_pii else raw_val
                        except Exception:
                            pass

                    clean_label = (ap.redact_text(label) if redact_pii else label)[:90]
                    short_role = ROLE_SHORT.get(role_raw, role_raw or "widget")
                    score = 2.0 if is_interactive else 0.7
                    if focused:
                        score += 1.5
                    if editable:
                        score += 1.0
                    found.append(UIElement(
                        id="",
                        role=short_role,
                        name=clean_label or short_role,
                        rect=rect,
                        source="atspi",
                        value=val[:90],
                        focused=focused,
                        checked=checked,
                        sensitive=sensitive,
                        editable=editable,
                        clickable=is_interactive,
                        score=score,
                        _atspi_node=node,
                    ))

            nchild = min(node.get_child_count(), 80)
            for idx in range(nchild):
                if visited >= max_nodes or time.monotonic() > deadline:
                    break
                ch = node.get_child_at_index(idx)
                if ch is not None:
                    walk(ch, depth + 1)
        except Exception:
            return

    for app in top_apps:
        walk(app, 0)

    dedup: list[UIElement] = []
    for el in sorted(found, key=lambda e: (-e.score, e.rect.y, e.rect.x)):
        if any(_rect_iou(el.rect, prev.rect) > 0.8 and el.name == prev.name for prev in dedup):
            continue
        dedup.append(el)
        if len(dedup) >= max_elements:
            break

    dedup.sort(key=lambda e: (e.rect.y // 24, e.rect.x))
    for idx, el in enumerate(dedup, 1):
        el.id = f"e{idx}"
    return fix_device_px(dedup, active_window)


def _window_scale(win: dict[str, Any]) -> float:
    """The scale of the monitor under the window's centre (1.0 when unknown)."""
    try:
        from .hypr_ipc import hypr_request
        cx = int(win.get("x", 0)) + int(win.get("w", 0)) // 2
        cy = int(win.get("y", 0)) + int(win.get("h", 0)) // 2
        for m in compact_monitors(hypr_request("monitors", as_json=True) or []):
            if m["x"] <= cx < m["x"] + m["w"] and m["y"] <= cy < m["y"] + m["h"]:
                return float(m["scale"] or 1.0)
    except Exception:
        pass
    return 1.0


def fix_device_px(els: list[UIElement], win: dict[str, Any], scale: float | None = None) -> list[UIElement]:
    """Chromium-family browsers and Electron apps on Wayland report page content (the `document web` node and
    everything in it) in DEVICE pixels relative to the window, while the window position and the browser's own
    toolbar are logical pixels. On a 1.25-scaled display every page box came out 1.25x too far from the window's
    corner, so a click on its centre missed (measured: button at (767,467) reported at (913,560)).
    A page box that runs past the window's own right or bottom edge can only be device pixels: that box and
    every element inside it are divided by the monitor scale. Nothing changes at scale 1, nor once the
    browser reports logical pixels (the page box then fits inside the window)."""
    ww, wh = int(win.get("w", 0) or 0), int(win.get("h", 0) or 0)
    if ww <= 20 or wh <= 20 or not els:
        return els
    docs = [e for e in els if e.role in ("document web", "document") and e.source == "atspi"]
    if not docs:
        return els
    wx, wy = int(win.get("x", 0) or 0), int(win.get("y", 0) or 0)
    slack = 1.03
    over = [d for d in docs if (d.rect.x - wx) + d.rect.w > ww * slack or (d.rect.y - wy) + d.rect.h > wh * slack]
    if not over:
        return els
    sc = scale if scale is not None else _window_scale(win)
    if sc <= 1.01:
        return els
    boxes = [(d.rect.x - wx, d.rect.y - wy, d.rect.w, d.rect.h) for d in over]
    for e in els:
        if e.source != "atspi":
            continue
        rx, ry = e.rect.x - wx, e.rect.y - wy
        if not any(bx - 2 <= rx and by - 2 <= ry and rx + e.rect.w <= bx + bw + 2 and ry + e.rect.h <= by + bh + 2
                   for bx, by, bw, bh in boxes):
            continue        # the browser's own toolbar / tabs: already logical
        e.rect = Rect(wx + int(round(rx / sc)), wy + int(round(ry / sc)),
                      max(1, int(round(e.rect.w / sc))), max(1, int(round(e.rect.h / sc))))
    return els


PREFERRED_ATSPI_ACTIONS = ("click", "press", "activate", "jump", "toggle", "open")


def _atspi_node_safe(node: Any) -> bool:
    """
    Verifies an AT-SPI2 node is live, visible, enabled (SENSITIVE), and NOT owned by Quickshell HUD.
    Fails closed whenever state or application metadata cannot be inspected.
    """
    if node is None:
        return False
    try:
        import gi  # type: ignore
        gi.require_version("Atspi", "2.0")
        from gi.repository import Atspi  # type: ignore
        states = node.get_state_set()
        if states is None:
            return False
        if states.contains(Atspi.StateType.DEFUNCT):
            return False
        if not (states.contains(Atspi.StateType.SHOWING) and states.contains(Atspi.StateType.VISIBLE)):
            return False
        if not states.contains(Atspi.StateType.SENSITIVE):
            return False
        app = node.get_application()
        if app is None:
            return False
        pid = int(app.get_process_id() or 0)
        if pid > 0:
            try:
                if pathlib.Path(f"/proc/{pid}/comm").read_text().strip() == "quickshell":
                    return False
            except Exception:
                pass
        if "quickshell" in (app.get_name() or "").lower():
            return False
        return True
    except Exception:
        return False


def _atspi_grab_focus(node: Any) -> bool:
    """Attempts semantic focus on an AT-SPI2 node and confirms FOCUSED state."""
    try:
        import gi  # type: ignore
        gi.require_version("Atspi", "2.0")
        from gi.repository import Atspi  # type: ignore
        comp = node.get_component_iface()
        if comp is not None:
            comp.grab_focus()
        states = node.get_state_set()
        return bool(states is not None and states.contains(Atspi.StateType.FOCUSED))
    except Exception:
        return False


def _agentd_call_act(params: dict[str, Any]) -> dict[str, Any] | None:
    """Runs an action through obuntu-agentd (agent layer on); None when it is off or unreachable."""
    try:
        from . import agentd_client
        if not agentd_client.available():
            return None
        return agentd_client.call("act", timeout=3.0, **params)
    except Exception:
        return None


def _agentd_act(params: dict[str, Any]) -> tuple[bool, str]:
    d = _agentd_call_act(params)
    if d is None:
        return False, "agentd unavailable"
    return bool(d.get("ok")), str(d.get("msg") or d.get("error") or "agentd act")


def atspi_invoke_click(el: UIElement | None) -> tuple[bool, str]:
    """
    Directly invokes a widget's semantic AT-SPI2 Action (click/press/activate/toggle)
    without needing fragile pixel aim — ideal for weak models and HiDPI windows.
    Returns (False, reason) whenever pointer click fallback should be used instead.
    """
    if el is None or el.source != "atspi" or el.sensitive:
        return False, "no direct AT-SPI node"
    if el._agentd_ref:
        ok, msg = _agentd_act({"op": "invoke", "ref": el._agentd_ref})
        if ok:
            return True, f"{msg} on {el.name} [{el.id}]"
    if el._atspi_ref is not None:
        wp = waypilot_bin()
        if wp:
            bus, opath = el._atspi_ref
            try:
                r = subprocess.run(
                    [wp, "atspi-click", "--bus", bus, "--path", opath],
                    capture_output=True, text=True, timeout=2.0,
                )
                if r.returncode == 0:
                    return True, f"{(r.stdout or 'AT-SPI(rust)').strip()} on {el.name} [{el.id}]"
                return False, (r.stderr or r.stdout or "waypilot atspi-click failed").strip()
            except Exception as e:
                return False, f"waypilot atspi-click error: {e}"
    if el._atspi_node is None:
        return False, "no direct AT-SPI node"
    node = el._atspi_node
    if not _atspi_node_safe(node):
        return False, "AT-SPI node stale or ineligible"
    try:
        act = node.get_action_iface()
        if act is None:
            return False, "no Action interface"
        n = int(act.get_n_actions() or 0)
        if n <= 0:
            return False, "zero AT-SPI actions"
        best_idx = -1
        best_name = ""
        best_rank = len(PREFERRED_ATSPI_ACTIONS) + 1
        for i in range(min(n, 12)):
            aname = (act.get_action_name(i) or "").strip().lower()
            if aname in PREFERRED_ATSPI_ACTIONS:
                rank = PREFERRED_ATSPI_ACTIONS.index(aname)
                if rank < best_rank:
                    best_rank = rank
                    best_idx = i
                    best_name = aname
        if best_idx < 0:
            return False, "no standard click/activate action"
        if act.do_action(best_idx):
            return True, f"AT-SPI {best_name} on {el.name} [{el.id}]"
        return False, f"AT-SPI {best_name} returned false"
    except Exception as e:
        return False, f"AT-SPI invoke error: {e}"


def atspi_set_text(el: UIElement | None, text: str, *, focus: bool = False) -> tuple[str, str, bool]:
    """
    Directly sets text in an AT-SPI2 EditableText field with strict read-back verification.
    Returns (status, msg, focused):
      - status == "ok": verified exact write; `focused` indicates whether node holds keyboard focus.
      - status == "mutated": field buffer changed partially (e.g., autocomplete/maxlength) — caller
        MUST clear/select-all before falling back to `wtype` to avoid double-typed text!
      - status == "noop": field untouched; caller can safely click + `wtype`.
    """
    if el is None or el.source != "atspi" or not el.editable or el.sensitive:
        return "noop", "not an AT-SPI editable field", False
    if "\n" in (text or "") or "\r" in (text or ""):
        return "noop", "multiline text uses focus-checked wtype", False
    clean = re.sub(r"[\x00-\x08\x0b-\x1f\x7f]", "", text or "")
    if el._agentd_ref:
        d = _agentd_call_act({"op": "set_text", "ref": el._agentd_ref, "text": clean, "focus": bool(focus)})
        if d is not None and d.get("status") in ("ok", "mutated"):
            return str(d["status"]), f"{d.get('msg', 'agentd set_text')} in {el.name} [{el.id}]", bool(d.get("focused"))
    if el._atspi_ref is not None:
        wp = waypilot_bin()
        if wp:
            bus, opath = el._atspi_ref
            cmd = [wp, "atspi-set-text", "--bus", bus, "--path", opath, "--text", clean]
            if focus:
                cmd.append("--focus")
            try:
                r = subprocess.run(cmd, capture_output=True, text=True, timeout=2.0)
                if r.returncode == 0 and r.stdout.strip():
                    d = json.loads(r.stdout)
                    st = str(d.get("status", "noop"))
                    if st not in ("ok", "mutated", "noop"):
                        st = "noop"
                    msg = str(d.get("msg", "AT-SPI(rust) set_text"))
                    return st, f"{msg} in {el.name} [{el.id}]", bool(d.get("focused", False))
            except Exception as e:
                return "noop", f"waypilot atspi-set-text error: {e}", False
            return "noop", "waypilot atspi-set-text failed", False
    if el._atspi_node is None:
        return "noop", "not an AT-SPI editable field", False
    node = el._atspi_node
    if not _atspi_node_safe(node):
        return "noop", "AT-SPI node stale or ineligible", False
    try:
        et = node.get_editable_text_iface()
        ti = node.get_text_iface()
        if et is None or ti is None:
            return "noop", "no EditableText/Text interface", False
        before_n = int(ti.get_character_count() or 0)
        before_val = ti.get_text(0, before_n) if before_n > 0 else ""
        if not et.set_text_contents(clean):
            return "noop", "set_text_contents returned false", False
        # Read-back verification (many Chromium/GTK fields pretend success without mutating DOM!)
        after_n = int(ti.get_character_count() or 0)
        actual = ti.get_text(0, after_n) if after_n > 0 else ""
        if actual != clean:
            st = "mutated" if actual != before_val else "noop"
            return st, "AT-SPI read-back mismatch", False
        is_focused = _atspi_grab_focus(node) if focus else False
        return "ok", f"AT-SPI set_text ({len(clean)} chars) in {el.name} [{el.id}]", is_focused
    except Exception as e:
        return "noop", f"AT-SPI set_text error: {e}", False


# ---------------------------------------------------------------------------
# Tier 2: Dark-Theme-Aware Local Tesseract TSV OCR + Password Redaction
# ---------------------------------------------------------------------------

def capture_screenshot(region: Rect | None = None, out_path: str | None = None) -> tuple[str, Rect]:
    if not shutil.which("grim") or not os.environ.get("WAYLAND_DISPLAY"):
        return "", region or Rect(0, 0, 1920, 1080)
    if not out_path:
        out_path = _new_temp_png("cap-")
    cmd = ["grim", "-t", "png", "-l", "1"]
    origin = region or Rect(0, 0, 1920, 1080)
    if region and region.w > 10 and region.h > 10:
        cmd.extend(["-g", f"{region.x},{region.y} {region.w}x{region.h}"])
    cmd.append(out_path)
    try:
        r = subprocess.run(cmd, capture_output=True, timeout=4)
        if r.returncode == 0 and pathlib.Path(out_path).is_file():
            return out_path, origin
    except Exception:
        pass
    pathlib.Path(out_path).unlink(missing_ok=True)
    return "", origin


# Hyprland keeps drawing a closing layer (AI Hub, launcher, a panel) or window for its fade/popin
# animation (fade 300 ms, windows 400 ms in hyprland.conf) after `hyprctl layers`/`clients` stop
# listing it. A capture inside that window OCRs a screen that no longer exists.
SETTLE_MS = 450
CONFIRM_GAP_S = 0.15
CONFIRM_MAX_SHOTS = 4
CONFIRM_SAME_BITS = 2


def capture_settled(
    region: Rect | None = None,
    *,
    settled_ms: int | None = None,
    capture: Callable[[Rect | None], tuple[str, Rect]] | None = None,
    dhash: Callable[[str], str] | None = None,
    sleep: Callable[[float], None] = time.sleep,
) -> tuple[str, Rect]:
    """A screenshot of a screen that has stopped changing.

    settled_ms (from obuntu-agentd: ms since the last open/close/move/focus/layer event) known:
    wait out the rest of SETTLE_MS, then one capture. Unknown (agent layer off): capture until two
    shots a short gap apart have the same dHash (at most CONFIRM_MAX_SHOTS), keep the newest."""
    capture = capture or capture_screenshot
    dhash = dhash or compute_dhash
    if settled_ms is not None:
        if 0 <= settled_ms < SETTLE_MS:
            sleep((SETTLE_MS - settled_ms) / 1000.0)
        return capture(region)
    path, origin = capture(region)
    if not path:
        return path, origin
    prev = dhash(path)
    for _ in range(CONFIRM_MAX_SHOTS - 1):
        sleep(CONFIRM_GAP_S)
        nxt, n_origin = capture(region)
        if not nxt:
            break
        pathlib.Path(path).unlink(missing_ok=True)
        path, origin = nxt, n_origin
        cur = dhash(path)
        dist = dhash_distance(prev, cur)
        if dist is None or dist <= CONFIRM_SAME_BITS:
            break
        prev = cur
    return path, origin


def encode_image_for_vlm(image_path: str, *, max_edge: int = 800, quality: int = 78) -> str:
    """
    Resizes & JPEG-encodes a captured PNG in memory for fast local VLM inference
    (3-5x smaller payloads than full-res PNG while preserving sharp UI grounding).
    Falls back cleanly to raw PNG base64 if Pillow is unavailable.
    """
    if not image_path:
        return ""
    p = pathlib.Path(image_path)
    if not p.is_file():
        return ""
    try:
        from PIL import Image  # type: ignore
        with Image.open(p) as raw:
            im = raw.convert("RGB")
            w, h = im.size
            longest = max(w, h)
            if longest > max_edge > 0:
                ratio = max_edge / longest
                im = im.resize((max(1, int(round(w * ratio))), max(1, int(round(h * ratio)))), Image.Resampling.LANCZOS)
            buf = io.BytesIO()
            im.save(buf, format="JPEG", quality=max(40, min(95, int(quality))), optimize=True)
            return base64.b64encode(buf.getvalue()).decode("ascii")
    except Exception:
        try:
            return base64.b64encode(p.read_bytes()).decode("ascii")
        except Exception:
            return ""


def _blackout_sensitive_rects(image_path: str, origin: Rect, elements: list[UIElement]) -> None:
    sensitive = [e.rect for e in elements if e.sensitive]
    if not sensitive or not image_path or not pathlib.Path(image_path).is_file():
        return
    wp = waypilot_bin()
    if wp:
        try:
            cmd = [
                wp, "blackout", image_path,
                f"{origin.x},{origin.y},{origin.w},{origin.h}",
                *[f"{r.x},{r.y},{r.w},{r.h}" for r in sensitive],
            ]
            r = subprocess.run(cmd, capture_output=True, timeout=2.5)
            if r.returncode == 0:
                return
        except Exception:
            pass
    try:
        from PIL import Image, ImageDraw  # type: ignore
        with Image.open(image_path) as im:
            im = im.convert("RGB")
            pw, ph = im.size
            sx = pw / max(1, origin.w)
            sy = ph / max(1, origin.h)
            draw = ImageDraw.Draw(im)
            for r in sensitive:
                x1 = max(0, int((r.x - origin.x) * sx))
                y1 = max(0, int((r.y - origin.y) * sy))
                x2 = min(pw - 1, int((r.x + r.w - origin.x) * sx))
                y2 = min(ph - 1, int((r.y + r.h - origin.y) * sy))
                if x2 > x1 and y2 > y1:
                    draw.rectangle([x1, y1, x2, y2], fill=(0, 0, 0))
            im.save(image_path, format="PNG")
    except Exception:
        pass


def compute_dhash(image_path: str) -> str:
    if not image_path or not pathlib.Path(image_path).is_file():
        return ""
    wp = waypilot_bin()
    if wp:
        try:
            r = subprocess.run([wp, "dhash", image_path], capture_output=True, text=True, timeout=2.0)
            h = (r.stdout or "").strip().lower()
            if r.returncode == 0 and len(h) == 16 and all(c in "0123456789abcdef" for c in h):
                return h
        except Exception:
            pass
    try:
        from PIL import Image  # type: ignore
        with Image.open(image_path) as im:
            g = im.convert("L").resize((9, 8))
            px = list(g.getdata())
        bits = 0
        for row in range(8):
            for col in range(8):
                bits = (bits << 1) | (1 if px[row * 9 + col] > px[row * 9 + col + 1] else 0)
        return f"{bits:016x}"
    except Exception:
        return ""


def dhash_distance(h1: str, h2: str) -> int | None:
    """Returns Hamming distance between two dHashes, or None if either hash is unavailable."""
    if not h1 or not h2:
        return None
    try:
        return (int(h1, 16) ^ int(h2, 16)).bit_count()
    except Exception:
        return None


def collect_ocr_elements(
    image_path: str,
    origin: Rect,
    existing: list[UIElement],
    *,
    max_elements: int = 45,
    redact_pii: bool = True,
) -> list[UIElement]:
    if not image_path or not pathlib.Path(image_path).is_file() or not shutil.which("tesseract"):
        return []

    scale_x = 1.0
    scale_y = 1.0
    ocr_input_path = image_path
    tmp_ocr = ""
    try:
        from PIL import Image, ImageOps, ImageStat  # type: ignore
        with Image.open(image_path) as raw:
            pw, ph = raw.size
            gray = raw.convert("L")
            if ImageStat.Stat(gray).mean[0] < 115:
                gray = ImageOps.invert(gray)
            gray = ImageOps.autocontrast(gray)
            phys_scale = pw / max(1, origin.w)
            up = 2 if phys_scale < 1.4 else 1
            if up > 1:
                gray = gray.resize((pw * up, ph * up), Image.Resampling.LANCZOS)
            scale_x = origin.w / max(1, gray.width)
            scale_y = origin.h / max(1, gray.height)
            tmp_ocr = _new_temp_png("ocr-")
            gray.save(tmp_ocr, format="PNG")
            ocr_input_path = tmp_ocr
    except Exception:
        pass

    env = dict(os.environ)
    env["OMP_THREAD_LIMIT"] = "1"
    try:
        r = subprocess.run(
            ["tesseract", ocr_input_path, "stdout", "-l", "eng", "--oem", "1", "--psm", "11", "tsv"],
            capture_output=True, text=True, timeout=6, env=env,
        )
        if r.returncode != 0:
            return []
    except Exception:
        return []
    finally:
        if tmp_ocr:
            pathlib.Path(tmp_ocr).unlink(missing_ok=True)

    lines: dict[tuple[int, int, int], list[dict[str, Any]]] = {}
    for row_ln in r.stdout.splitlines()[1:]:
        cols = row_ln.split("\t")
        if len(cols) < 12:
            continue
        txt = cols[11].strip()
        if not txt:
            continue
        try:
            conf = float(cols[10])
            if conf < 50:
                continue
            key = (int(cols[2]), int(cols[3]), int(cols[4]))
            lines.setdefault(key, []).append({
                "x": int(cols[6]),
                "y": int(cols[7]),
                "w": int(cols[8]),
                "h": int(cols[9]),
                "text": txt,
            })
        except ValueError:
            continue

    phrases: list[tuple[Rect, str]] = []
    for words in lines.values():
        words.sort(key=lambda w: w["x"])
        cur_words: list[dict[str, Any]] = []
        for w in words:
            if not cur_words:
                cur_words = [w]
                continue
            prev = cur_words[-1]
            gap = w["x"] - (prev["x"] + prev["w"])
            if gap > max(26, prev["h"] * 1.4):
                phrases.append(_merge_words(cur_words, origin, scale_x, scale_y))
                cur_words = [w]
            else:
                cur_words.append(w)
        if cur_words:
            phrases.append(_merge_words(cur_words, origin, scale_x, scale_y))

    out: list[UIElement] = []
    idx = 1
    for rect, text in phrases:
        if len(text) < 2 or rect.w < 6 or rect.h < 6:
            continue
        if any(_rect_iou(rect, e.rect) > 0.45 for e in existing):
            continue
        clean = (ap.redact_text(text) if redact_pii else text)[:80]
        out.append(UIElement(
            id=f"t{idx}",
            role="text",
            name=clean,
            rect=rect,
            source="ocr",
            clickable=True,
            score=1.0,
        ))
        idx += 1
        if len(out) >= max_elements:
            break
    return out


def _merge_words(words: list[dict[str, Any]], origin: Rect, sx: float, sy: float) -> tuple[Rect, str]:
    x1 = min(w["x"] for w in words)
    y1 = min(w["y"] for w in words)
    x2 = max(w["x"] + w["w"] for w in words)
    y2 = max(w["y"] + w["h"] for w in words)
    rect = Rect(
        origin.x + int(round(x1 * sx)),
        origin.y + int(round(y1 * sy)),
        max(8, int(round((x2 - x1) * sx))),
        max(8, int(round((y2 - y1) * sy))),
    )
    return rect, " ".join(w["text"] for w in words)


# ---------------------------------------------------------------------------
# Tier 3: Set-of-Mark (SoM) Annotated Screenshot + A1..H6 Canvas Grid
# ---------------------------------------------------------------------------

def render_som_image(
    screenshot_path: str,
    origin: Rect,
    elements: list[UIElement],
    *,
    out_path: str | None = None,
    include_grid: bool = False,
    max_width: int = 1280,
) -> str:
    if not screenshot_path or not pathlib.Path(screenshot_path).is_file():
        return ""
    try:
        from PIL import Image, ImageDraw  # type: ignore
    except Exception:
        return screenshot_path

    is_transient = not out_path
    if is_transient:
        out_path = _new_temp_png("som-")

    with Image.open(screenshot_path) as raw:
        im = raw.convert("RGB")
        orig_w, orig_h = im.size
        if orig_w > max_width:
            ratio = max_width / orig_w
            im = im.resize((max_width, max(1, int(orig_h * ratio))))
        im_w, im_h = im.size
        sx = im_w / max(1, origin.w)
        sy = im_h / max(1, origin.h)

        draw = ImageDraw.Draw(im)

        if include_grid:
            cols, rows = 8, 6
            for c in range(1, cols):
                gx = int(c * im_w / cols)
                draw.line([(gx, 0), (gx, im_h)], fill=(120, 140, 170), width=1)
            for r in range(1, rows):
                gy = int(r * im_h / rows)
                draw.line([(0, gy), (im_w, gy)], fill=(120, 140, 170), width=1)
            for r in range(rows):
                for c in range(cols):
                    label = f"{chr(65 + c)}{r + 1}"
                    lx = int((c + 0.04) * im_w / cols)
                    ly = int((r + 0.04) * im_h / rows)
                    draw.rectangle([lx, ly, lx + 22, ly + 13], fill=(15, 23, 42))
                    draw.text((lx + 3, ly + 1), label, fill=(148, 163, 184))

        for el in elements[:60]:
            x1 = int(round((el.rect.x - origin.x) * sx))
            y1 = int(round((el.rect.y - origin.y) * sy))
            x2 = int(round((el.rect.x + el.rect.w - origin.x) * sx))
            y2 = int(round((el.rect.y + el.rect.h - origin.y) * sy))
            if x2 <= 0 or y2 <= 0 or x1 >= im_w or y1 >= im_h:
                continue
            x1, y1 = max(0, x1), max(0, y1)
            x2, y2 = min(im_w - 1, x2), min(im_h - 1, y2)

            if el.sensitive:
                draw.rectangle([x1, y1, x2, y2], fill=(0, 0, 0), outline=(244, 63, 94), width=2)
                continue

            if el.source == "cdp":
                color = (168, 85, 247)
            elif el.source == "atspi":
                color = (56, 189, 248)
            else:
                color = (245, 158, 11)
            if el.editable:
                color = (34, 197, 94)
            draw.rectangle([x1, y1, x2, y2], outline=color, width=2)
            tag_w = max(20, len(el.id) * 7 + 6)
            ty1 = max(0, y1 - 14)
            draw.rectangle([x1, ty1, min(im_w - 1, x1 + tag_w), ty1 + 14], fill=color)
            draw.text((x1 + 3, ty1 + 1), el.id, fill=(11, 15, 23))

        if is_transient:
            im.save(out_path, format="PNG", compress_level=1)
        else:
            im.save(out_path, format="PNG", optimize=True)
    return out_path


# ---------------------------------------------------------------------------
# Unified Observe Pipeline + Deterministic Fuzzy Target Resolution
# ---------------------------------------------------------------------------

def observe_desktop(
    *,
    tier: str = "auto",  # auto | atspi | ocr | full
    need_som: bool = False,
    need_dhash: bool = False,
    include_grid: bool = False,
    som_out_path: str | None = None,
    redact_pii: bool = True,
    max_elements: int = 65,
    hud: Any = None,
    include_clipboard: bool = False,
) -> ScreenState:
    # Agent layer on: one call to obuntu-agentd returns the Hyprland context and the cached,
    # event-refreshed AT-SPI elements (no fresh tree walk). Off or unreachable: the direct path.
    daemon_els: list[UIElement] | None = None
    via_daemon = _agentd_snapshot(elements=tier in ("auto", "atspi", "full"), max_elements=max_elements,
                                  redact_pii=redact_pii)
    if via_daemon is not None:
        (monitors, windows, active, cursor), daemon_els = via_daemon
    else:
        monitors, windows, active, cursor = get_hyprland_context()
    settled_ms: int | None = active.pop("_settled_ms", None) if isinstance(active, dict) else None
    tiers: list[str] = ["hyprland"]
    elements: list[UIElement] = []
    browser_tabs: list[dict[str, Any]] = []

    if active.get("w", 0) > 40 and active.get("h", 0) > 40:
        cap_region = Rect(active["x"], active["y"], active["w"], active["h"])
    else:
        cap_region = focused_monitor_rect(monitors)

    # When capture AND semantic walks are both needed (tier=full, or auto/atspi + SoM/dHash),
    # run `grim` concurrently in a worker thread while CDP + AT-SPI2 I/O walks run on main!
    eager_capture = (tier == "full") or (tier in ("auto", "atspi") and (need_som or need_dhash))
    cap_result: list[tuple[str, Rect]] = []
    cap_thread: threading.Thread | None = None
    cap_lock = threading.Lock()
    hud_hidden = False
    abandoned = False

    def _restore_hud() -> None:
        nonlocal hud_hidden
        with cap_lock:
            if hud is not None and hud_hidden:
                hud_hidden = False
                hud.hide_for_capture(False)

    def _capture_worker(region: Rect) -> None:
        res = ("", region)
        try:
            res = capture_settled(region, settled_ms=settled_ms)
        finally:
            _restore_hud()
            with cap_lock:
                if abandoned:
                    if res[0]:
                        pathlib.Path(res[0]).unlink(missing_ok=True)
                else:
                    cap_result.append(res)

    # Tier 0: Obuntu's own panels first (exact rects); the bar and dock after the app's elements.
    ui_panels: list[UIElement] = []
    ui_chrome: list[UIElement] = []
    if tier in ("auto", "atspi", "full"):
        try:
            ui_panels, ui_chrome = obuntu_ui_elements(describe_obuntu_ui(), hypr_request("layers", as_json=True),
                                                      redact_pii=redact_pii)
        except Exception:
            ui_panels, ui_chrome = [], []
        if ui_panels or ui_chrome:
            tiers.append("obuntu-ui")
        elements.extend(ui_panels)

    try:
        if eager_capture:
            if hud is not None:
                with cap_lock:
                    hud.hide_for_capture(True)
                    hud_hidden = True
            cap_thread = threading.Thread(target=_capture_worker, args=(cap_region,), name="obuntu-grim", daemon=True)
            cap_thread.start()

        # Tier 1a: Live Browser CDP DOM (STRICTLY Chromium-family windows matching an HTTP(S) CDP tab!)
        if tier in ("auto", "atspi", "full"):
            try:
                from .browser_cdp import collect_cdp_elements, is_chromium_window
                if is_chromium_window(str(active.get("class", ""))):
                    cdp_cap = max(20, max_elements - (15 if tier == "full" else 0))
                    cdp_els, cdp_meta = collect_cdp_elements(active, max_elements=min(45, cdp_cap), redact_pii=redact_pii)
                    if cdp_meta.get("url"):
                        active["url"] = cdp_meta["url"]
                    if cdp_meta.get("tabs"):
                        browser_tabs = [
                            {"index": t["index"], "title": t["title"][:60], "url": t["url"][:90]}
                            for t in cdp_meta["tabs"][:12]
                        ]
                    if cdp_els:
                        tiers.append("cdp")
                        elements.extend(cdp_els)
            except Exception:
                pass

        if tier in ("auto", "atspi", "full"):
            atspi_els = daemon_els if daemon_els is not None else \
                collect_atspi_elements(active, max_elements=max_elements, redact_pii=redact_pii)
            if atspi_els:
                tiers.append("atspi")
                for ael in atspi_els:
                    if elements and any(_rect_iou(ael.rect, prev.rect) > 0.65 for prev in elements):
                        continue
                    elements.append(ael)
    except BaseException:
        if cap_thread is not None:
            cap_thread.join(timeout=4.5)
        with cap_lock:
            abandoned = True
            for p_raw, _ in cap_result:
                if p_raw:
                    pathlib.Path(p_raw).unlink(missing_ok=True)
            cap_result.clear()
        _restore_hud()
        raise
    finally:
        if cap_thread is not None:
            cap_thread.join(timeout=4.5)
            with cap_lock:
                if cap_thread.is_alive():
                    abandoned = True
        _restore_hud()

    shot_path = ""
    dhash = ""
    with cap_lock:
        if cap_result:
            shot_path, cap_region = cap_result[0]

    elements.extend(ui_chrome)
    need_ocr = tier in ("ocr", "full") or (tier == "auto" and len(elements) - len(ui_chrome) < 8)
    if (need_ocr or need_som or need_dhash) and not eager_capture:
        if hud is not None:
            hud.hide_for_capture(True)
        try:
            shot_path, cap_region = capture_settled(cap_region, settled_ms=settled_ms)
        finally:
            if hud is not None:
                hud.hide_for_capture(False)
    if shot_path:
        _blackout_sensitive_rects(shot_path, cap_region, elements)
        dhash = compute_dhash(shot_path)
    if need_ocr and shot_path:
        ocr_els = collect_ocr_elements(shot_path, cap_region, elements, redact_pii=redact_pii)
        # Almost no accessibility tree (games, canvas/Electron apps, remote desktops): the optional
        # on-device element detector adds buttons/fields/tabs with a role. Missing model or
        # onnxruntime = nothing happens (computer/screen_det.py).
        if sum(1 for e in elements if e.source in ("atspi", "cdp")) < 3:
            try:
                from . import screen_det
                det_els = screen_det.detect_elements(shot_path, cap_region, existing=elements, text_els=ocr_els)
            except Exception:
                det_els = []
            if det_els:
                tiers.append("detector")
                det_els, ocr_els = screen_det.merge_with_ocr(det_els, ocr_els)
                elements = elements + det_els
        if ocr_els:
            tiers.append("ocr")
            # Reserve slice for OCR on tier='full' so dense CDP+AT-SPI trees never drop OCR labels!
            sem_cap = max(20, max_elements - min(20, len(ocr_els))) if len(elements) + len(ocr_els) > max_elements else max_elements
            elements = elements[:sem_cap] + ocr_els[: max(0, max_elements - min(len(elements), sem_cap))]

    som_path = ""
    if need_som and shot_path:
        som_w = 1280 if som_out_path else 960
        som_path = render_som_image(shot_path, cap_region, elements, out_path=som_out_path, include_grid=include_grid, max_width=som_w)
        tiers.append("som")

    clip_info, clip_preview = clipboard_state(include_text=include_clipboard, redact_pii=redact_pii)

    return ScreenState(
        timestamp=time.time(),
        monitors=monitors,
        windows=windows,
        active_window=active,
        cursor=cursor,
        elements=elements[:max_elements],
        tiers_used=tiers,
        screenshot_path=shot_path,
        som_image_path=som_path,
        dhash=dhash,
        clipboard_preview=clip_preview,
        clipboard_info=clip_info,
        browser_tabs=browser_tabs,
    )


def clipboard_state(*, include_text: bool = False, redact_pii: bool = True,
                    run: Callable[..., Any] | None = None) -> tuple[str, str]:
    """(info, text). By default the clipboard's CONTENTS are never read: only its MIME types, so a
    model learns "has text" and nothing more. include_text (one call asked AND the owner turned on
    [computer] allow_clipboard_read) reads up to 120 chars, PII-redacted unless redaction is off."""
    run = run or subprocess.run
    if not shutil.which("wl-paste") or not os.environ.get("WAYLAND_DISPLAY"):
        return "", ""
    try:
        r = run(["wl-paste", "--list-types"], capture_output=True, text=True, timeout=0.6)
    except Exception:
        return "", ""
    types = [t.strip() for t in (r.stdout or "").splitlines() if t.strip()] if r.returncode == 0 else []
    if not types:
        return "empty", ""
    if not any(t.startswith("text/") or t in ("UTF8_STRING", "STRING", "TEXT") for t in types):
        return ("has an image" if any(t.startswith("image/") for t in types) else "has data"), ""
    if not include_text:
        return "has text", ""
    try:
        r = run(["wl-paste", "--type", "text/plain", "--no-newline"], capture_output=True, text=True, timeout=0.6)
    except Exception:
        return "has text", ""
    raw_c = (r.stdout or "").strip() if r.returncode == 0 else ""
    if not raw_c:
        return "has text", ""
    clipped = raw_c[:120]
    return f"has text, {len(raw_c)} chars", (ap.redact_text(clipped) if redact_pii else clipped)


# ---------------------------------------------------------------------------
# Tier 0: Obuntu's own shell UI (Quickshell layer surfaces give no usable AT-SPI tree)
# ---------------------------------------------------------------------------

UI_INTERACTIVE = {"button", "check box", "radio button", "entry", "page tab", "menu item", "list item",
                  "slider", "combo box", "link", "spin button"}
CHROME_NAMESPACES = {"obuntu-dock"}          # always on screen: listed after the app's own elements


def _shell_qml() -> str:
    user = pathlib.Path.home() / ".config/quickshell/obuntu/shell.qml"
    return str(user if user.is_file() else pathlib.Path("/usr/share/obuntu/quickshell/shell.qml"))


def describe_obuntu_ui(run: Callable[..., Any] | None = None) -> dict[str, Any] | None:
    """`qs -p shell.qml ipc call ui describe` (overlays/UiDescribe.qml): every visible Obuntu shell window and
    its controls. None when Quickshell isn't reachable."""
    run = run or subprocess.run
    if not shutil.which("qs") or not os.environ.get("WAYLAND_DISPLAY"):
        return None
    try:
        r = run(["qs", "-p", _shell_qml(), "ipc", "call", "ui", "describe"], capture_output=True, text=True, timeout=1.5)
        d = json.loads((r.stdout or "").strip() or "null") if r.returncode == 0 else None
    except Exception:
        return None
    return d if isinstance(d, dict) and isinstance(d.get("windows"), list) else None


# Layers that take the keyboard while they are up. A question for the person (password prompt, script form, screen-share
# picker) is never described to an agent, so it has to be recognised here: otherwise the app underneath looked focused.
PRIVATE_LAYERS = {"obuntu-form", "obuntu-polkit", "obuntu-share-picker"}
KEY_LAYERS = {"obuntu-dock-keys"}                    # the dock's window picker


def open_layers() -> set[str]:
    return {x["ns"] for x in _layer_rects(hypr_request("layers", as_json=True))}


def private_prompt() -> str:
    """The layer of an open question for the person, or ''."""
    return next(iter(sorted(open_layers() & PRIVATE_LAYERS)), "")


def keyboard_focus(desc: dict[str, Any] | None = None, active: dict[str, Any] | None = None,
                   *, describe: Callable[[], dict[str, Any] | None] | None = None) -> dict[str, Any]:
    """Where the NEXT key press goes. An Obuntu panel (layer surface) that holds the keyboard wins
    over Hyprland's active window, which stays the app underneath while a panel is focused:
      {"kind": "obuntu-ui", "ns", "name", "role"}   a control in an Obuntu panel
      {"kind": "obuntu-layer", "ns"}                 an Obuntu panel, no control focused
      {"kind": "obuntu-private", "ns"}               a question for the person: agents never type into it
      {"kind": "window", "address", "class"}          an app window
      {"kind": "none"}"""
    up = open_layers()
    if up & PRIVATE_LAYERS:
        return {"kind": "obuntu-private", "ns": sorted(up & PRIVATE_LAYERS)[0]}
    if up & KEY_LAYERS:
        return {"kind": "obuntu-layer", "ns": sorted(up & KEY_LAYERS)[0]}
    if desc is None:
        desc = (describe or describe_obuntu_ui)()
    for w in (desc or {}).get("windows") or []:
        for c in w.get("controls") or []:
            if c.get("focused"):
                return {"kind": "obuntu-ui", "ns": w.get("ns", ""), "name": str(c.get("name", ""))[:80],
                        "role": c.get("role", ""), "secret": bool(c.get("sensitive"))}
    for w in (desc or {}).get("windows") or []:
        if w.get("keyboard"):
            return {"kind": "obuntu-layer", "ns": w.get("ns", "")}
    if active is None:
        a = hypr_request("activewindow", as_json=True)
        active = a if isinstance(a, dict) else {}
    if active.get("address"):
        return {"kind": "window", "address": active.get("address", ""), "class": active.get("class", "")}
    return {"kind": "none"}


def focus_label(f: dict[str, Any]) -> str:
    k = f.get("kind")
    if k == "obuntu-ui":
        return f"the Obuntu control \"{f.get('name') or f.get('role')}\""
    if k == "obuntu-layer":
        return "an Obuntu panel"
    if k == "obuntu-private":
        return "a question for the person at the computer"
    if k == "window":
        return f"the {f.get('class') or 'app'} window"
    return "nothing"


DESTRUCTIVE_KEYS = {"ctrl+a", "ctrl+x", "ctrl+w", "ctrl+q", "ctrl+shift+w", "ctrl+shift+q", "alt+f4", "delete",
                    "backspace", "ctrl+backspace", "ctrl+delete", "shift+delete", "ctrl+shift+delete", "ctrl+d",
                    "ctrl+k", "ctrl+u"}


def _norm_combo(keys: str) -> str:
    parts = [p.strip().lower() for p in re.split(r"[+\s]+", keys or "") if p.strip()]
    alias = {"control": "ctrl", "del": "delete", "bksp": "backspace", "back_space": "backspace", "return": "enter"}
    parts = [alias.get(p, p) for p in parts]
    mods = sorted(p for p in parts if p in ("ctrl", "alt", "shift", "super"))
    rest = [p for p in parts if p not in ("ctrl", "alt", "shift", "super")]
    return "+".join(mods + rest)


def focus_target_of(el: UIElement | None, active: dict[str, Any] | None) -> dict[str, Any] | None:
    """What an agent aimed its last click/type at, in keyboard_focus() terms."""
    if el is not None and el.source == "obuntu-ui":
        return {"kind": "obuntu-ui", "name": el.name, "role": el.role}
    if active and active.get("address"):
        return {"kind": "window", "address": active.get("address", ""), "class": active.get("class", "")}
    return None


def keyboard_refusal(target: dict[str, Any] | None, focus: dict[str, Any], keys: str = "") -> str:
    """'' when keys/text may go ahead, else a plain refusal. Keys go only where the agent aimed:
    the Obuntu control it clicked (focus still in an Obuntu panel) or the app window it worked in.
    Destructive combos (select-all, delete, close...) need such a target, never a guess."""
    if focus.get("kind") == "obuntu-private":
        return ("Refused: a question for the person at the computer is open (a password, a confirmation or a screen share). "
                "Nothing was typed. Wait until they have answered it.")
    destructive = bool(keys) and _norm_combo(keys) in DESTRUCTIVE_KEYS
    if target is None:
        if destructive:
            return (f"Refused: '{keys}' could delete or close something and nothing was clicked or named first. "
                    f"Keyboard focus is on {focus_label(focus)}. Click the field first.")
        return ""
    fk = focus.get("kind")
    if target.get("kind") == "obuntu-ui":
        if fk in ("obuntu-ui", "obuntu-layer"):
            return ""
    elif target.get("kind") == "window":
        if fk == "window" and focus.get("address") == target.get("address"):
            return ""
    return (f"Refused: keyboard focus is on {focus_label(focus)}, not {focus_label(target)}. "
            "Nothing was typed. Click the target again first.")


def _layer_rects(layers: Any) -> list[dict[str, Any]]:
    out = []
    for mon_name, mon in (layers or {}).items() if isinstance(layers, dict) else []:
        for lvl in ((mon or {}).get("levels") or {}).values():
            for l in lvl or []:
                if isinstance(l, dict):
                    out.append({"monitor": mon_name, "ns": str(l.get("namespace", "")), "x": int(l.get("x", 0)),
                                "y": int(l.get("y", 0)), "w": int(l.get("w", 0)), "h": int(l.get("h", 0))})
    return out


def obuntu_ui_elements(desc: dict[str, Any] | None, layers: Any, *, redact_pii: bool = True,
                       start: int = 1) -> tuple[list[UIElement], list[UIElement]]:
    """(panel elements, chrome elements) in global coordinates. Each described window is placed on
    the Hyprland layer with the same namespace and size (and monitor, when known)."""
    if not desc:
        return [], []
    placed = _layer_rects(layers)
    panels: list[UIElement] = []
    chrome: list[UIElement] = []
    used: set[int] = set()
    n = start
    for win in desc.get("windows") or []:
        ns, ww, wh = str(win.get("ns", "")), int(win.get("w", 0)), int(win.get("h", 0))
        cands = [i for i, l in enumerate(placed) if i not in used and l["ns"] == ns
                 and abs(l["w"] - ww) <= 2 and abs(l["h"] - wh) <= 2]
        cands.sort(key=lambda i: placed[i]["monitor"] != win.get("screen"))
        if not cands:
            continue                                     # can't place it: never guess coordinates
        used.add(cands[0])
        lay = placed[cands[0]]
        is_chrome = ns in CHROME_NAMESPACES or (wh <= 48 and ww >= 600)
        for c in win.get("controls") or []:
            role = str(c.get("role", ""))
            name = str(c.get("name", ""))[:80]
            sens = bool(c.get("sensitive"))
            val = "" if sens else str(c.get("value", ""))[:60]
            if redact_pii:
                name = ap.redact_text(name)[:80]
                val = ap.redact_text(val)[:60] if val else ""
            el = UIElement(
                id=f"u{n}", role=role, name=name,
                rect=Rect(lay["x"] + int(c.get("x", 0)), lay["y"] + int(c.get("y", 0)),
                          max(1, int(c.get("w", 1))), max(1, int(c.get("h", 1)))),
                source="obuntu-ui", value=val, focused=bool(c.get("focused")), checked=c.get("checked"),
                sensitive=sens, editable=bool(c.get("editable")), clickable=role in UI_INTERACTIVE,
                score=1.0,
            )
            n += 1
            (chrome if is_chrome else panels).append(el)
    return panels, chrome


# Obuntu's own windows (titles are ours, not the owner's): dev.obuntu.*, obuntu-*, quickshell.
OBUNTU_CLASS_RE = re.compile(r"^(?:dev\.obuntu\.|org\.obuntu\.|obuntu|quickshell$)", re.I)


def window_title_for_model(win: dict[str, Any], *, active: bool, redact: bool = True, limit: int = 80) -> str:
    """Titles of the owner's own apps leak what they're doing (mail subjects, chats, documents).
    With redaction on: the focused (target) window's title goes through the PII redactor, other
    windows show their app class only; Obuntu's own windows keep their titles."""
    title = str(win.get("title", "") or "")
    if not redact:
        return title[:limit]
    if OBUNTU_CLASS_RE.match(str(win.get("class", "") or "")):
        return title[:limit]
    if not active:
        return ""
    return ap.redact_text(title)[:limit]


def cleanup_state_files(state: ScreenState | None) -> None:
    if state is None:
        return
    rdir = str(get_runtime_dir())
    for p in (state.screenshot_path, state.som_image_path):
        if p and p.startswith(rdir):
            pathlib.Path(p).unlink(missing_ok=True)


def resolve_grid_cell(cell: str, bounds: Rect) -> tuple[int, int, Rect] | None:
    """Resolves grid:C4 or uppercase A1..H6 visual grid coordinates into exact screen coordinates."""
    m = re.fullmatch(r"(?:grid:)([A-Ha-h])([1-6])|([A-H])([1-6])", cell.strip())
    if not m:
        return None
    col_ch = m.group(1) or m.group(3)
    row_ch = m.group(2) or m.group(4)
    col = ord(col_ch.upper()) - ord("A")
    row = int(row_ch) - 1
    cw = bounds.w / 8.0
    ch = bounds.h / 6.0
    rx = bounds.x + int(round(col * cw))
    ry = bounds.y + int(round(row * ch))
    rect = Rect(rx, ry, max(10, int(round(cw))), max(10, int(round(ch))))
    return rect.cx, rect.cy, rect


def _fuzzy_ratio(a: str, b: str) -> float:
    try:
        from rapidfuzz import fuzz  # type: ignore
        return max(fuzz.token_set_ratio(a, b), fuzz.ratio(a, b)) / 100.0
    except Exception:
        return difflib.SequenceMatcher(None, a, b).ratio()


def resolve_target(
    target: Any,
    state: ScreenState,
) -> tuple[int, int, Rect, str, UIElement | None] | None:
    """
    Deterministic target resolver:
      1. Exact element ID ('e4', 't2', '[e4]', or bare integer '4' -> 'e4')
      2. Raw coordinates ([x, y] or '420, 300')
      3. Grid cell ('C4' or 'grid:C4')
      4. Fuzzy semantic label match against AT-SPI + OCR elements
    """
    if target is None:
        return None

    if isinstance(target, (list, tuple)) and len(target) == 2:
        try:
            x, y = int(float(target[0])), int(float(target[1]))
            return x, y, Rect(x - 16, y - 16, 32, 32), f"({x},{y})", None
        except Exception:
            return None

    s = str(target).strip()
    if not s:
        return None
    s_clean = s.strip("[]() ")

    id_lookup = {e.id.lower(): e for e in state.elements}
    low = s_clean.lower()
    if low in id_lookup:
        el = id_lookup[low]
        return el.rect.cx, el.rect.cy, el.rect, f"{el.name} [{el.id}]", el
    if low.isdigit():
        for prefix in ("b", "e", "t"):
            cand = f"{prefix}{low}"
            if cand in id_lookup:
                el = id_lookup[cand]
                return el.rect.cx, el.rect.cy, el.rect, f"{el.name} [{el.id}]", el

    m_xy = re.fullmatch(r"(\d+)\s*[,\s]\s*(\d+)", s_clean)
    if m_xy:
        x, y = int(m_xy.group(1)), int(m_xy.group(2))
        return x, y, Rect(x - 16, y - 16, 32, 32), f"({x},{y})", None

    win = state.active_window
    bounds = Rect(win["x"], win["y"], win["w"], win["h"]) if win.get("w", 0) > 20 else focused_monitor_rect(state.monitors)
    grid = resolve_grid_cell(s_clean, bounds)
    if grid:
        cx, cy, r = grid
        return cx, cy, r, f"grid {s_clean.upper()}", None

    q_tokens = set(re.findall(r"[a-z0-9]+", low))
    best_score = 0.0
    best_el: UIElement | None = None
    for el in state.elements:
        en = el.name.lower()
        er = el.role.lower()
        if not en:
            continue
        score = 0.0
        if low == en:
            score = 1.0
        elif low in en:
            score = 0.85 + 0.1 * (len(low) / max(1, len(en)))
        elif en in low:
            score = 0.78
        else:
            e_tokens = set(re.findall(r"[a-z0-9]+", f"{en} {er}"))
            overlap = len(q_tokens & e_tokens) / max(1, len(q_tokens)) if q_tokens else 0.0
            fuzz_sc = _fuzzy_ratio(low, en)
            score = max(overlap * 0.82, fuzz_sc * 0.80)
        if el.clickable:
            score += 0.05
        if score > best_score:
            best_score = score
            best_el = el

    if best_el is not None and best_score >= 0.48:
        return best_el.rect.cx, best_el.rect.cy, best_el.rect, f"{best_el.name} [{best_el.id}]", best_el

    return None


def suggest_closest_elements(query: str, state: ScreenState, *, limit: int = 3) -> list[str]:
    """
    Returns top closest visible elements when a weak model misses a target, so the history
    error message coaches it immediately ('Did you mean: [e4] "Save changes", ...?').
    """
    q = (query or "").strip().lower()
    if not q or not state.elements:
        return []
    scored: list[tuple[float, UIElement]] = []
    for el in state.elements:
        if not el.name:
            continue
        sc = _fuzzy_ratio(q, el.name.lower())
        if q in el.name.lower():
            sc += 0.35
        scored.append((sc, el))
    scored.sort(key=lambda t: t[0], reverse=True)
    return [f"[{el.id}] \"{el.name[:32]}\"" for sc, el in scored[:limit] if sc >= 0.25]


def find_window_at(x: int, y: int, windows: list[dict[str, Any]], *, active_workspace: str = "") -> dict[str, Any] | None:
    """Returns the window containing logical coordinates (x, y), preferring the active workspace."""
    hits = [
        w for w in windows
        if w.get("w", 0) > 10 and w.get("h", 0) > 10
        and w["x"] <= x <= w["x"] + w["w"] and w["y"] <= y <= w["y"] + w["h"]
    ]
    if not hits:
        return None
    if active_workspace:
        same_ws = [w for w in hits if str(w.get("workspace", "")) == str(active_workspace)]
        if same_ws:
            hits = same_ws
    # Prefer smallest containing window (floating/dialog over tiled backdrop)
    hits.sort(key=lambda w: (w["w"] * w["h"]))
    return hits[0]


def observe_window(
    target_win: dict[str, Any],
    *,
    redact_pii: bool = True,
    max_elements: int = 65,
) -> tuple[list[UIElement], str]:
    """Observes a specific window (e.g., hovered window during macro recording) via CDP + AT-SPI + OCR."""
    elements: list[UIElement] = []
    try:
        from .browser_cdp import collect_cdp_elements, is_chromium_window
        if is_chromium_window(str(target_win.get("class", ""))):
            cdp_els, cdp_meta = collect_cdp_elements(target_win, max_elements=45, redact_pii=redact_pii)
            if cdp_meta.get("url"):
                target_win["url"] = cdp_meta["url"]
            elements.extend(cdp_els)
    except Exception:
        pass
    atspi_els = collect_atspi_elements(target_win, max_elements=max_elements, redact_pii=redact_pii)
    for ael in atspi_els:
        if elements and any(_rect_iou(ael.rect, prev.rect) > 0.65 for prev in elements):
            continue
        elements.append(ael)
    shot = ""
    if target_win.get("w", 0) > 40 and target_win.get("h", 0) > 40:
        reg = Rect(target_win["x"], target_win["y"], target_win["w"], target_win["h"])
        shot, reg = capture_screenshot(reg)
        if shot:
            _blackout_sensitive_rects(shot, reg, elements)
            elements.extend(collect_ocr_elements(shot, reg, elements, redact_pii=redact_pii))
    return elements[:max_elements], shot


def extract_screen_text(
    state: ScreenState | None = None,
    *,
    redact_pii: bool = True,
    max_chars: int = 3500,
    hud: Any = None,
) -> tuple[bool, str]:
    """
    1-step readable text extraction from the active window:
      1. Live browser CDP DOM text (headings + body) if a Chromium-family window matches an HTTP(S) CDP tab
      2. Else local AT-SPI2 + Tesseract OCR full-window read
    Lets tiny text-only models read entire pages/dialogs cleanly in 1 step!
    """
    st = state
    own_state = False
    if st is None:
        st = observe_desktop(tier="atspi", redact_pii=redact_pii, hud=hud)
        own_state = True
    try:
        try:
            from .browser_cdp import cdp_extract_page_text, is_chromium_window
            if is_chromium_window(str(st.active_window.get("class", ""))):
                ok_cdp, txt_cdp = cdp_extract_page_text(st.active_window, redact_pii=redact_pii, max_chars=max_chars)
                if ok_cdp and txt_cdp.strip():
                    return True, txt_cdp
        except Exception:
            pass

        # Fallback: full AT-SPI + OCR capture of active window
        full_st = observe_desktop(tier="full", redact_pii=redact_pii, hud=hud)
        try:
            lines: list[str] = []
            aw = full_st.active_window or {}
            if aw:
                lines.append(f"WINDOW: {aw.get('class', '?')} — {aw.get('title', '')}")
            seen: set[str] = set()
            for el in full_st.elements:
                if el.sensitive:
                    continue
                row = f"{el.name}" + (f" = {el.value}" if el.value else "")
                if row and row not in seen:
                    seen.add(row)
                    lines.append(row)
            out = "\n".join(lines).strip()
            if redact_pii and out:
                out = ap.redact_text(out)
            return bool(out), out[:max_chars] or "(no readable text found in active window)"
        finally:
            cleanup_state_files(full_st)
    finally:
        if own_state:
            cleanup_state_files(st)


def select_model_elements(state: ScreenState, *, compact: bool = True, goal_hint: str = "") -> list[UIElement]:
    """
    Deterministic element selector shared by BOTH `format_for_model()` and `build_step_schema()`
    so the constrained `element_id` GBNF enum is ALWAYS 100% synchronized with the prompt!
    """
    max_els = 45 if compact else 75
    els = list(state.elements)
    if goal_hint and len(els) > max_els:
        gtoks = set(re.findall(r"[a-z0-9]{3,}", goal_hint.lower()))
        def rel_key(e: UIElement) -> tuple[int, float]:
            etoks = set(re.findall(r"[a-z0-9]{3,}", f"{e.name} {e.role}".lower()))
            return (-len(gtoks & etoks), -e.score)
        els = sorted(els, key=rel_key)[:max_els]
        els.sort(key=lambda e: (e.rect.y // 24, e.rect.x))
    else:
        els = els[:max_els]
    return els


def format_for_model(
    state: ScreenState,
    *,
    compact: bool = True,
    goal_hint: str = "",
    elements: list[UIElement] | None = None,
    system_state: str = "",
    redact: bool = True,
) -> str:
    lines: list[str] = ["<screen untrusted>"]

    aw = state.active_window
    if aw:
        lines.append(
            f"ACTIVE WINDOW: {aw.get('class', '?')} — \"{window_title_for_model(aw, active=True, redact=redact)}\" "
            f"(ws:{aw.get('workspace', '?')}, rect:{aw.get('x', 0)},{aw.get('y', 0)} {aw.get('w', 0)}x{aw.get('h', 0)})"
        )
    else:
        lines.append("ACTIVE WINDOW: none")

    if state.windows:
        win_brief = []
        for w in state.windows[:8]:
            is_active = bool(aw) and (w.get("focused") or (aw.get("address") and w.get("address") == aw.get("address")))
            t = window_title_for_model(w, active=bool(is_active), redact=redact, limit=30)
            win_brief.append(f"{w.get('class', '?')}(" + (f"\"{t}\"," if t else "") + f"ws:{w.get('workspace', '?')})")
        lines.append("OPEN WINDOWS: " + " | ".join(win_brief))

    if system_state:  # Obuntu Agent API: settings the model can read and change with "set"
        lines.append(system_state[:400])

    if state.browser_tabs:
        tab_brief = [f"#{t['index']} \"{(ap.redact_text(t['title']) if redact else t['title'])[:28]}\""
                     for t in state.browser_tabs[:6]]
        lines.append("BROWSER TABS (CDP): " + " | ".join(tab_brief))

    els = list(elements) if elements is not None else select_model_elements(state, compact=compact, goal_hint=goal_hint)

    lines.append(f"PERCEPTION: {', '.join(state.tiers_used)} ({len(els)} elements)")
    if els:
        lines.append("ELEMENTS (pick an ID like b1/e1/t1 — NEVER guess pixel coords):")
        for e in els:
            flags = []
            if e.focused:
                flags.append("focused")
            if e.editable:
                flags.append("editable")
            if e.checked is True:
                flags.append("checked")
            elif e.checked is False:
                flags.append("unchecked")
            if e.sensitive:
                flags.append("SENSITIVE")
            val_s = f' val="{e.value[:40]}"' if e.value else ""
            flg_s = f" [{','.join(flags)}]" if flags else ""
            lines.append(f"  [{e.id}] {e.role} \"{e.name[:64]}\"{val_s}{flg_s}")
    else:
        lines.append("ELEMENTS: (none exposed — use open_app, open_url, key shortcuts, or locate_visual)")

    if state.clipboard_preview:      # only when one call asked for it and policy allows it
        lines.append(f"CLIPBOARD ({state.clipboard_info or 'text'}): \"{state.clipboard_preview[:70]}\"")
    elif state.clipboard_info:
        lines.append(f"CLIPBOARD: {state.clipboard_info} (contents not shared)")
    try:
        from .recipes import list_recipes_for_window
        recs = list_recipes_for_window(str(aw.get("class", "")))
        if recs:
            lines.append("RECIPES (1-step safe playbooks): " + ", ".join(recs[:12]))
    except Exception:
        pass
    try:
        from .macros import list_macro_names
        mnames = list_macro_names()
        if mnames:
            lines.append("MACROS (user-saved 1-step workflows): " + ", ".join(mnames[:10]))
    except Exception:
        pass
    lines.append("</screen>")

    return "\n".join(lines)
