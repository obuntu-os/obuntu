"""Multi-layout window management for Obuntu (Hyprland 0.53+).

Supported layouts:
  freedom  Floating, centered overlays (macOS, Windows & ChromeOS style) + edge snapping
  stacked  Full-area tabbed window stack using Hyprland native groups & Obuntu theme colours
  tiling   Classic Hyprland dwindle split tiling
  master   One primary master pane + side stack

Persisted in ~/.config/obuntu/window-layout.conf (sourced by hyprland.conf).
"""
from __future__ import annotations

import json
import os
import pathlib
import re
import subprocess
from typing import Any, Callable

LAYOUTS: tuple[str, ...] = ("freedom", "stacked", "tiling", "master")
DEFAULT_LAYOUT = "tiling"
SOURCE_LINE = "source = ~/.config/obuntu/window-layout.conf"

LAYOUT_INFO: dict[str, dict[str, str]] = {
    "freedom": {
        "id": "freedom",
        "label": "Freedom",
        "short": "Floating overlays",
        "description": "Floating, centered overlays (macOS, Windows & ChromeOS style) with edge snapping",
    },
    "stacked": {
        "id": "stacked",
        "label": "Stacked",
        "short": "Tabbed full-area stack",
        "description": "Windows stack into a single full-area tabbed view with a themed tab bar",
    },
    "tiling": {
        "id": "tiling",
        "label": "Tiling",
        "short": "Split panes (dwindle)",
        "description": "Classic Hyprland dwindle split tiling",
    },
    "master": {
        "id": "master",
        "label": "Master",
        "short": "Primary pane + side stack",
        "description": "One primary master pane with secondary windows stacked beside it",
    },
}

LAYOUT_ALIASES: dict[str, str] = {
    "freedom": "freedom",
    "floating": "freedom",
    "float": "freedom",
    "overlay": "freedom",
    "free": "freedom",
    "stacked": "stacked",
    "stack": "stacked",
    "tabbed": "stacked",
    "tabs": "stacked",
    "group": "stacked",
    "tiling": "tiling",
    "tile": "tiling",
    "dwindle": "tiling",
    "splits": "tiling",
    "master": "master",
    "master-stack": "master",
}

SNAP_ALIASES: dict[str, str] = {
    "left": "left",
    "l": "left",
    "right": "right",
    "r": "right",
    "maximize": "maximize",
    "maximise": "maximize",
    "max": "maximize",
    "full": "maximize",
    "up": "maximize",
    "u": "maximize",
    "center": "center",
    "centre": "center",
    "down": "center",
    "d": "center",
    "restore": "center",
    "top-left": "top-left",
    "top-right": "top-right",
    "bottom-left": "bottom-left",
    "bottom-right": "bottom-right",
}


def config_home() -> pathlib.Path:
    cfg = os.environ.get("XDG_CONFIG_HOME")
    if cfg:
        return pathlib.Path(cfg)
    return pathlib.Path(os.environ.get("HOME") or os.path.expanduser("~")) / ".config"


def layout_conf_path() -> pathlib.Path:
    return config_home() / "obuntu" / "window-layout.conf"


def hyprland_conf_path() -> pathlib.Path:
    return config_home() / "hypr" / "hyprland.conf"


def runtime_state_path() -> pathlib.Path:
    rt = os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}"
    return pathlib.Path(rt) / "obuntu-layout-state.json"


def normalize_layout(name: str) -> str:
    key = (name or "").strip().lower()
    if key in LAYOUT_ALIASES:
        return LAYOUT_ALIASES[key]
    raise ValueError(f"unknown layout {name!r} (expected one of: {', '.join(LAYOUTS)})")


def normalize_snap(name: str) -> str:
    key = (name or "").strip().lower()
    if key in SNAP_ALIASES:
        return SNAP_ALIASES[key]
    raise ValueError(f"unknown snap target {name!r} (expected: left, right, maximize, center)")


def next_layout(current: str) -> str:
    try:
        cur = normalize_layout(current)
    except ValueError:
        cur = DEFAULT_LAYOUT
    idx = LAYOUTS.index(cur)
    return LAYOUTS[(idx + 1) % len(LAYOUTS)]


def render_layout_conf(mode: str) -> str:
    """Return Hyprland 0.53+ config content for the given window layout."""
    m = normalize_layout(mode)
    header = (
        f"# obuntu-layout: {m}\n"
        "# Managed by `obuntu-window layout`. User overrides belong in ~/.config/hypr/user.conf\n"
    )
    if m == "freedom":
        return header + (
            "\n"
            "general {\n"
            "    layout = dwindle\n"
            "}\n"
            "\n"
            "group {\n"
            "    auto_group = false\n"
            "}\n"
            "\n"
            "# Freedom (Floating / Overlay — macOS, Windows & ChromeOS style):\n"
            "# Normal app windows open cleanly as floating, centered overlays instead of\n"
            "# slicing the screen into tiled sections. Explicit rules in windowrules.conf\n"
            "# (sourced after this file) and user.conf preserve sizes for PiP & dialogs.\n"
            "windowrule {\n"
            "    name = obuntu-layout-freedom\n"
            "    match:class = ^(.+)$\n"
            "    match:float = false\n"
            "    match:fullscreen = false\n"
            "    match:pin = false\n"
            "    float = on\n"
            "    center = on\n"
            "    size = monitor_w*0.76 monitor_h*0.78\n"
            "}\n"
        )
    if m == "stacked":
        return header + (
            "\n"
            "general {\n"
            "    layout = dwindle\n"
            "}\n"
            "\n"
            "# Stacked (Tabbed windows): windows stack into a single full-area tabbed\n"
            "# view styled with Obuntu's active theme palette instead of slicing tiles.\n"
            "group {\n"
            "    auto_group = true\n"
            "    insert_after_current = true\n"
            "    drag_into_group = 1\n"
            "    merge_groups_on_drag = true\n"
            "    merge_groups_on_groupbar = true\n"
            "    col.border_active = $ubu_accent\n"
            "    col.border_inactive = $ubu_border_inactive\n"
            "    col.border_locked_active = $ubu_accent2\n"
            "    col.border_locked_inactive = $ubu_border_inactive\n"
            "\n"
            "    groupbar {\n"
            "        enabled = true\n"
            "        height = 22\n"
            "        font_size = 11\n"
            "        render_titles = true\n"
            "        gradients = true\n"
            "        rounding = 6\n"
            "        indicator_height = 2\n"
            "        gaps_in = 3\n"
            "        gaps_out = 4\n"
            "        col.active = $ubu_accent\n"
            "        col.inactive = $ubu_surface\n"
            "        col.locked_active = $ubu_accent2\n"
            "        col.locked_inactive = $ubu_surface\n"
            "        text_color = $ubu_fg\n"
            "        text_color_inactive = $ubu_muted\n"
            "    }\n"
            "}\n"
            "\n"
            "windowrule {\n"
            "    name = obuntu-layout-stacked\n"
            "    match:class = ^(.+)$\n"
            "    match:float = false\n"
            "    match:fullscreen = false\n"
            "    match:pin = false\n"
            "    group = set\n"
            "}\n"
        )
    if m == "master":
        return header + (
            "\n"
            "general {\n"
            "    layout = master\n"
            "}\n"
            "\n"
            "group {\n"
            "    auto_group = false\n"
            "}\n"
        )
    # tiling (dwindle)
    return header + (
        "\n"
        "general {\n"
        "    layout = dwindle\n"
        "}\n"
        "\n"
        "group {\n"
        "    auto_group = false\n"
        "}\n"
    )


def parse_layout_conf(text: str) -> str:
    """Parse layout name from window-layout.conf text."""
    for ln in (text or "").splitlines()[:10]:
        m = re.match(r"^\s*#\s*obuntu-layout\s*:\s*([a-zA-Z0-9_-]+)", ln)
        if m:
            try:
                return normalize_layout(m.group(1))
            except ValueError:
                pass
    if "obuntu-layout-freedom" in (text or ""):
        return "freedom"
    if re.search(r"^\s*auto_group\s*=\s*(true|yes|on|1)\b", text or "", re.M):
        return "stacked"
    if re.search(r"^\s*layout\s*=\s*master\b", text or "", re.M):
        return "master"
    return DEFAULT_LAYOUT


def read_layout(path: pathlib.Path | None = None) -> str:
    p = path or layout_conf_path()
    try:
        return parse_layout_conf(p.read_text())
    except OSError:
        return DEFAULT_LAYOUT


def write_layout_conf(mode: str, path: pathlib.Path | None = None) -> pathlib.Path:
    p = path or layout_conf_path()
    content = render_layout_conf(mode)
    p.parent.mkdir(parents=True, exist_ok=True)
    tmp = p.with_name(f".{p.name}.{os.getpid()}.tmp")
    tmp.write_text(content)
    os.replace(tmp, p)
    return p


def ensure_layout_conf(path: pathlib.Path | None = None) -> pathlib.Path:
    """Ensure window-layout.conf exists (preserving any saved choice)."""
    p = path or layout_conf_path()
    mode = read_layout(p) if p.is_file() else DEFAULT_LAYOUT
    return write_layout_conf(mode, p)


def ensure_source_line(hypr_conf: pathlib.Path | None = None) -> bool:
    """Ensure user's hyprland.conf sources ~/.config/obuntu/window-layout.conf.

    Inserts right before windowrules.conf (so explicit overlay/dialog rules win
    over freedom's general float rule), falling back to before user.conf or EOF.
    Returns True if the file was updated.
    """
    p = hypr_conf or hyprland_conf_path()
    if not p.is_file():
        return False
    text = p.read_text()
    if "window-layout.conf" in text:
        return False
    lines = text.splitlines()
    insert_at = len(lines)
    for marker in ("/usr/share/obuntu/hypr/windowrules.conf", "hypr/user.conf", "# User overrides"):
        idx = next((i for i, ln in enumerate(lines) if marker in ln), None)
        if idx is not None:
            insert_at = idx
            break
    snippet = [
        "# Active window layout mode (managed by obuntu-window layout)",
        SOURCE_LINE,
        "",
    ]
    new_lines = lines[:insert_at] + snippet + lines[insert_at:]
    tmp = p.with_name(f".{p.name}.{os.getpid()}.tmp")
    tmp.write_text("\n".join(new_lines) + "\n")
    os.replace(tmp, p)
    return True


def status_payload(path: pathlib.Path | None = None) -> dict[str, Any]:
    p = path or layout_conf_path()
    cur = read_layout(p)
    info = LAYOUT_INFO[cur]
    return {
        "layout": cur,
        "label": info["label"],
        "short": info["short"],
        "description": info["description"],
        "layouts": [LAYOUT_INFO[k] for k in LAYOUTS],
        "config_path": str(p),
    }


TITLEBAR_HEIGHTS: dict[str, int] = {"small": 22, "normal": 26, "large": 32}
NO_TITLEBAR_CLASS_RE = re.compile(
    r"^(obuntu-float|dev\.obuntu\.float|zenity|hyprland-share-picker|"
    r"org\.pulseaudio\.pavucontrol|xdg-desktop-portal-gtk)$"
)


def active_titlebar_height(
    win: dict[str, Any] | None = None,
    titlebars_path: pathlib.Path | None = None,
) -> int:
    """Return the active hyprbars height (px) rendered above a floating window's client rect.

    Hyprland's `movewindowpixel` positions the client content area, while `hyprbars` draws its
    title bar *above* `at[1]`. Returning the rendered bar height lets snapping and maximise reserve
    room for the title bar so it never clips behind the top bar or overlaps another snapped tile.
    """
    if isinstance(win, dict):
        if win.get("grouped"):
            return 0
        cls = str(win.get("class") or win.get("initialClass") or "")
        if cls and NO_TITLEBAR_CLASS_RE.match(cls):
            return 0

    cfg_dir = titlebars_path.parent if titlebars_path else (config_home() / "obuntu")
    conf_p = cfg_dir / "titlebars.conf"
    json_p = titlebars_path or (cfg_dir / "titlebars.json")

    enabled: bool | None = None
    mode = "floating"
    height = 0

    if json_p.is_file():
        try:
            raw = json.loads(json_p.read_text(encoding="utf-8"))
            if isinstance(raw, dict):
                enabled = bool(raw.get("enabled", True))
                mode = str(raw.get("mode") or ("floating" if enabled else "off")).lower()
                if mode == "off":
                    enabled = False
                height = TITLEBAR_HEIGHTS.get(str(raw.get("size") or "normal"), 26)
        except (OSError, ValueError):
            pass

    if enabled is None and conf_p.is_file():
        try:
            txt = conf_p.read_text(encoding="utf-8", errors="replace")
            if "enabled = true" in txt:
                m = re.search(r"^\s*bar_height\s*=\s*(\d+)", txt, re.M)
                height = int(m.group(1)) if m else 26
                enabled = True
                mode = "floating" if "obuntu-no-titlebar-tiled" in txt else "all"
            else:
                enabled = False
        except OSError:
            pass

    if not enabled or height <= 0:
        return 0
    if isinstance(win, dict) and mode == "floating" and not win.get("floating", True):
        return 0
    return height


def compute_snap_rect(
    area: tuple[int, int, int, int],
    side: str,
    gap: int = 8,
    titlebar_h: int = 0,
) -> tuple[int, int, int, int]:
    """Compute (x, y, w, h) for snapping a floating window inside usable monitor area.

    When `titlebar_h > 0`, shifts the client top down by `titlebar_h` and reduces client height
    by `titlebar_h` so the hyprbars title bar rendered above `y` stays strictly inside the slot.
    """
    x, y, w, h = area
    mode = normalize_snap(side)
    g = max(0, int(gap))
    inner_w = max(200, w - 2 * g)
    inner_h = max(160, h - 2 * g)

    if mode == "maximize":
        rx, ry, rw, rh = x + g, y + g, inner_w, inner_h
    elif mode == "center":
        cw = max(min(480, inner_w), min(inner_w, int(round(w * 0.76))))
        ch = max(min(360, inner_h), min(inner_h, int(round(h * 0.78))))
        rx, ry, rw, rh = x + (w - cw) // 2, y + (h - ch) // 2, cw, ch
    else:
        half_w = max(160, (w - 3 * g) // 2)
        right_w = max(160, inner_w - half_w - g)
        half_h = max(120, (h - 3 * g) // 2)
        bottom_h = max(120, inner_h - half_h - g)

        if mode == "left":
            rx, ry, rw, rh = x + g, y + g, half_w, inner_h
        elif mode == "right":
            rx, ry, rw, rh = x + g + half_w + g, y + g, right_w, inner_h
        elif mode == "top-left":
            rx, ry, rw, rh = x + g, y + g, half_w, half_h
        elif mode == "top-right":
            rx, ry, rw, rh = x + g + half_w + g, y + g, right_w, half_h
        elif mode == "bottom-left":
            rx, ry, rw, rh = x + g, y + g + half_h + g, half_w, bottom_h
        else:
            # bottom-right
            rx, ry, rw, rh = x + g + half_w + g, y + g + half_h + g, right_w, bottom_h

    tb = max(0, int(titlebar_h))
    if tb > 0:
        tb = min(tb, max(0, rh - 120))
        ry += tb
        rh -= tb
    return rx, ry, rw, rh


def compute_cascade_rect(area: tuple[int, int, int, int], index: int, total: int, gap: int = 8) -> tuple[int, int, int, int]:
    """Compute a clean centered (or softly cascaded) overlay rect for freedom mode."""
    x, y, w, h = area
    g = max(0, int(gap))
    inner_w = max(200, w - 2 * g)
    inner_h = max(160, h - 2 * g)
    cw = max(min(480, inner_w), min(inner_w, int(round(w * 0.74))))
    ch = max(min(360, inner_h), min(inner_h, int(round(h * 0.76))))
    cx = x + (w - cw) // 2
    cy = y + (h - ch) // 2
    if total <= 1:
        return cx, cy, cw, ch
    step = 28
    span = min(total - 1, 5)
    offset = (index % 6) - span / 2.0
    rx = int(round(cx + offset * step))
    ry = int(round(cy + offset * step))
    rx = max(x + g, min(x + w - g - cw, rx))
    ry = max(y + g, min(y + h - g - ch, ry))
    return rx, ry, cw, ch


def monitor_usable_area(monitors: list[dict[str, Any]], monitor_id: Any = None) -> tuple[int, int, int, int]:
    """Usable (x, y, w, h) in layout pixels after reserved bar/dock insets."""
    if not monitors:
        return 0, 0, 1920, 1080
    m = (
        next((mon for mon in monitors if monitor_id is not None and mon.get("id") == monitor_id), None)
        or next((mon for mon in monitors if mon.get("focused")), None)
        or monitors[0]
    )
    sc = float(m.get("scale") or 1)
    w, h = float(m["width"]) / sc, float(m["height"]) / sc
    if int(m.get("transform", 0)) % 2:
        w, h = h, w
    left, top, right, bottom = (m.get("reserved") or [0, 0, 0, 0])[:4]
    return int(m["x"] + left), int(m["y"] + top), max(200, int(w - left - right)), max(160, int(h - top - bottom))


def float_new_window(
    addr: str,
    *,
    hj: Callable[..., Any] | None = None,
    disp: Callable[..., None] | None = None,
) -> bool:
    """Float a window that just opened on an all-floating workspace, centred below the top bar like in Freedom.
    Left alone, Hyprland gave it the full screen, with its title bar behind the top bar. A window that already
    floats (a dialog) keeps its own size. True when it was placed."""
    hj, disp = hj or _default_hj, disp or _default_disp
    clients = hj("clients") or []
    c = next((c for c in clients if c.get("address") == addr), None)
    if not c or c.get("floating"):
        return False
    others = sum(1 for o in clients if o.get("workspace") == c.get("workspace") and o is not c and o.get("mapped", True))
    x, y, w, h = compute_cascade_rect(monitor_usable_area(hj("monitors") or [], c.get("monitor")), others, others + 1)
    disp("setfloating", f"address:{addr}")
    disp("resizewindowpixel", f"exact {w} {h},address:{addr}")
    disp("movewindowpixel", f"exact {x} {y},address:{addr}")
    return True


def _load_runtime_state(path: pathlib.Path | None = None) -> dict[str, Any]:
    p = path or runtime_state_path()
    try:
        d = json.loads(p.read_text())
        return d if isinstance(d, dict) else {}
    except (OSError, ValueError):
        return {}


def _save_runtime_state(data: dict[str, Any], path: pathlib.Path | None = None) -> None:
    p = path or runtime_state_path()
    try:
        p.parent.mkdir(parents=True, exist_ok=True)
        tmp = p.with_name(f".{p.name}.{os.getpid()}.tmp")
        tmp.write_text(json.dumps(data))
        os.replace(tmp, p)
    except OSError:
        pass


def _default_hj(*args: str) -> Any:
    r = subprocess.run(["hyprctl", "-j", *args], capture_output=True, text=True)
    try:
        return json.loads(r.stdout or "null")
    except ValueError:
        return None


def _default_disp(*args: str) -> None:
    subprocess.run(["hyprctl", "dispatch", *args], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def _default_reload() -> None:
    subprocess.run(["hyprctl", "reload"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def _default_keyword(key: str, val: str) -> None:
    subprocess.run(["hyprctl", "keyword", key, val], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def _active_ws_id(monitors: list[dict[str, Any]]) -> int | None:
    m = next((mon for mon in monitors if mon.get("focused")), monitors[0] if monitors else None)
    if not m:
        return None
    ws = m.get("activeWorkspace") or {}
    return ws.get("id")


def apply_layout_live(
    mode: str,
    prev_mode: str,
    *,
    hj: Callable[..., Any] = _default_hj,
    disp: Callable[..., None] = _default_disp,
    reload_fn: Callable[[], None] = _default_reload,
    keyword_fn: Callable[[str, str], None] = _default_keyword,
    state_path: pathlib.Path | None = None,
) -> None:
    """Apply a layout transition live inside a running Hyprland session."""
    m = normalize_layout(mode)
    reload_fn()

    monitors = hj("monitors") or []
    clients = [c for c in (hj("clients") or []) if isinstance(c, dict) and c.get("mapped", True) and not c.get("hidden", False)]
    ws_id = _active_ws_id(monitors)
    state = _load_runtime_state(state_path)
    tracked: set[str] = set(state.get("freedom_floated") or [])
    live_addrs = {c.get("address") for c in clients if c.get("address")}
    tracked &= live_addrs

    if m == "freedom":
        keyword_fn("group:auto_group", "false")
        if ws_id is not None:
            on_ws = [c for c in clients if (c.get("workspace") or {}).get("id") == ws_id and not c.get("floating")]
            # Back-to-front order so the previously focused window lands on top
            on_ws.sort(key=lambda c: c.get("focusHistoryID", 999), reverse=True)
            for idx, c in enumerate(on_ws):
                addr = c["address"]
                if c.get("grouped"):
                    disp("focuswindow", f"address:{addr}")
                    disp("moveoutofgroup")
                disp("setfloating", f"address:{addr}")
                area = monitor_usable_area(monitors, c.get("monitor"))
                rx, ry, rw, rh = compute_cascade_rect(area, idx, len(on_ws))
                disp("resizewindowpixel", f"exact {rw} {rh},address:{addr}")
                disp("movewindowpixel", f"exact {rx} {ry},address:{addr}")
                tracked.add(addr)
            if on_ws:
                top_addr = on_ws[-1]["address"]
                disp("focuswindow", f"address:{top_addr}")
                disp("alterzorder", f"top,address:{top_addr}")
        state["freedom_floated"] = sorted(tracked)
        _save_runtime_state(state, state_path)
        return

    # Leaving freedom: restore only the windows we floated back into tiling
    if tracked:
        for c in clients:
            addr = c.get("address")
            if addr in tracked and c.get("floating") and not c.get("pinned"):
                disp("settiled", f"address:{addr}")
        state["freedom_floated"] = []
        _save_runtime_state(state, state_path)

    if m == "stacked":
        keyword_fn("general:layout", "dwindle")
        keyword_fn("group:auto_group", "true")
        if ws_id is not None:
            ws_wins = [
                c for c in clients
                if (c.get("workspace") or {}).get("id") == ws_id
                and (not c.get("floating") or c.get("address") in tracked)
            ]
            if ws_wins:
                already_grouped = [c for c in ws_wins if c.get("grouped")]
                ungrouped = [c for c in ws_wins if not c.get("grouped")]
                if not already_grouped and ungrouped:
                    anchor = sorted(ungrouped, key=lambda c: (c.get("at", [0, 0])[0], c.get("at", [0, 0])[1]))[0]
                    disp("focuswindow", f"address:{anchor['address']}")
                    disp("togglegroup")
                    already_grouped = [anchor]
                    ungrouped = [c for c in ungrouped if c["address"] != anchor["address"]]
                if already_grouped and ungrouped:
                    ax, ay = (already_grouped[0].get("at") or [0, 0])[:2]
                    for c in ungrouped:
                        cx, cy = (c.get("at") or [0, 0])[:2]
                        dx, dy = ax - cx, ay - cy
                        if abs(dx) >= abs(dy):
                            primary = "l" if dx < 0 else "r"
                            dirs = (primary, "u" if dy < 0 else "d")
                        else:
                            primary = "u" if dy < 0 else "d"
                            dirs = (primary, "l" if dx < 0 else "r")
                        disp("focuswindow", f"address:{c['address']}")
                        disp("moveintogroup", dirs[0])
        return

    # tiling or master
    keyword_fn("group:auto_group", "false")
    keyword_fn("general:layout", "master" if m == "master" else "dwindle")
    if prev_mode == "stacked" and ws_id is not None:
        seen_groups: set[tuple[str, ...]] = set()
        for c in clients:
            if (c.get("workspace") or {}).get("id") != ws_id:
                continue
            grp = c.get("grouped") or []
            if grp:
                key = tuple(sorted(grp))
                if key in seen_groups:
                    continue
                seen_groups.add(key)
                disp("focuswindow", f"address:{c['address']}")
                disp("togglegroup")


def set_layout(
    mode: str,
    *,
    reload_live: bool = True,
    quiet: bool = False,
    conf_path: pathlib.Path | None = None,
    hypr_conf: pathlib.Path | None = None,
    hj: Callable[..., Any] = _default_hj,
    disp: Callable[..., None] = _default_disp,
    reload_fn: Callable[[], None] = _default_reload,
    keyword_fn: Callable[[str, str], None] = _default_keyword,
    notify_fn: Callable[[str, str], None] | None = None,
    state_path: pathlib.Path | None = None,
) -> dict[str, Any]:
    """Persist and optionally apply a window layout mode."""
    target = normalize_layout(mode)
    p = conf_path or layout_conf_path()
    prev = read_layout(p)
    write_layout_conf(target, p)
    ensure_source_line(hypr_conf)
    if reload_live and os.environ.get("HYPRLAND_INSTANCE_SIGNATURE"):
        apply_layout_live(
            target,
            prev,
            hj=hj,
            disp=disp,
            reload_fn=reload_fn,
            keyword_fn=keyword_fn,
            state_path=state_path,
        )
    if not quiet and notify_fn is not None:
        info = LAYOUT_INFO[target]
        notify_fn(f"Window layout: {info['label']}", info["short"])
    out = status_payload(p)
    out["previous"] = prev
    return out
