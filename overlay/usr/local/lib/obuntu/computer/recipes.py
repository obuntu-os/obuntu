"""
Deterministic App & System Recipes for Obuntu Computer Control.

Gives small/local/weak AI models 1-step reliable playbooks instead of multi-step GUI hunting,
and powers the Zero-LLM Fast Router for common desktop commands (0ms, 0 tokens).

Security guarantees:
  - Enforces active window group strictly (browser/files/editor/terminal recipes NEVER fire into
    a mismatched window class).
  - Checks `window_changed()` before sending any shortcut and strips CR/LF from typed arguments.
  - Only invokes safe WaylandActuator primitives (`press_key`, `type_text`, `open_url`) or
    curated Obuntu desktop helpers (`obuntu-toggle`, `obuntu-capture`, `obuntu-setup`, etc.).
  - Hides HUD before screenshot recipes and reaps/detaches children cleanly (zero zombies).
"""
from __future__ import annotations

import re
import shlex
import shutil
import subprocess
import time
import urllib.parse
from typing import Any

from . import TERMINAL_CLASSES
from .actuator import WaylandActuator
from .hypr_ipc import hypr_dispatch

BROWSER_EXACT = {
    "brave", "brave-browser", "firefox", "firefox-esr", "org.mozilla.firefox",
    "chromium", "chromium-browser", "google-chrome", "google-chrome-stable", "chrome",
    "zen", "zen-browser", "app.zen_browser.zen", "vivaldi", "vivaldi-stable",
    "librewolf", "org.gnome.epiphany", "epiphany", "floorp",
}
FILE_EXACT = {
    "thunar", "nautilus", "org.gnome.nautilus", "dolphin", "org.kde.dolphin", "nemo", "pcmanfm",
}
EDITOR_EXACT = {
    "code", "code-url-handler", "codium", "vscodium", "zed", "dev.zed.zed", "cursor", "sublime_text",
}
TERMINAL_SET = set(TERMINAL_CLASSES)

MULTISTEP_RE = re.compile(r"\band\s+(?:then\s+)?(?:click|open|select|go|copy|find|save|press|type|close)\b", re.IGNORECASE)


def window_group(active_class: str) -> str:
    cls = (active_class or "").strip().lower()
    if not cls:
        return "other"
    base = cls.split(".")[-1]
    if cls in BROWSER_EXACT or base in BROWSER_EXACT or cls.startswith(("brave-", "firefox-", "chromium-", "google-chrome-", "vivaldi-")):
        return "browser"
    if cls in FILE_EXACT or base in FILE_EXACT:
        return "files"
    if cls in EDITOR_EXACT or base in EDITOR_EXACT:
        return "editor"
    if cls in TERMINAL_SET or base in TERMINAL_SET or cls.startswith(("foot-", "kitty-", "ghostty-")):
        return "terminal"
    return "other"


RECIPES: dict[str, dict[str, Any]] = {
    # --- Browser ---
    "new_tab": {"group": "browser", "key": "Ctrl+t", "desc": "open new browser tab"},
    "close_tab": {"group": "browser", "key": "Ctrl+w", "desc": "close current tab"},
    "reopen_tab": {"group": "browser", "key": "Ctrl+Shift+t", "desc": "reopen closed tab"},
    "address_bar": {"group": "browser", "key": "Ctrl+l", "type_arg": True, "submit": True, "http_only": True, "desc": "focus URL bar (optional HTTP URL)"},
    "reload": {"group": "browser", "key": "Ctrl+r", "desc": "reload current page"},
    "back": {"group": "browser", "key": "Alt+Left", "desc": "browser back"},
    "forward": {"group": "browser", "key": "Alt+Right", "desc": "browser forward"},
    "next_tab": {"group": "browser", "key": "Ctrl+Tab", "desc": "switch to next tab"},
    "prev_tab": {"group": "browser", "key": "Ctrl+Shift+Tab", "desc": "switch to previous tab"},
    "find_in_page": {"group": "browser", "key": "Ctrl+f", "type_arg": True, "submit": False, "desc": "find text on page"},
    "web_search": {"group": "system", "kind": "web_search", "desc": "search the web for text"},
    # --- File Manager ---
    "open_location": {"group": "files", "key": "Ctrl+l", "type_arg": True, "submit": True, "desc": "go to folder path"},
    "new_folder": {"group": "files", "key": "Ctrl+Shift+n", "type_arg": True, "submit": True, "desc": "create folder"},
    "toggle_hidden": {"group": "files", "key": "Ctrl+h", "desc": "show/hide dotfiles"},
    "search_files": {"group": "files", "key": "Ctrl+f", "type_arg": True, "submit": False, "desc": "search files"},
    "parent_dir": {"group": "files", "key": "Alt+Up", "desc": "go to parent folder"},
    # --- Editor ---
    "save_file": {"group": "editor", "key": "Ctrl+s", "desc": "save current file"},
    "command_palette": {"group": "editor", "key": "Ctrl+Shift+p", "type_arg": True, "submit": False, "desc": "open command palette"},
    "quick_open": {"group": "editor", "key": "Ctrl+p", "type_arg": True, "submit": False, "desc": "quick open file"},
    # --- Terminal ---
    "clear_screen": {"group": "terminal", "key": "Ctrl+l", "desc": "clear terminal view"},
    # --- Obuntu System Helpers (always safe & available from any window) ---
    "toggle_nightlight": {"group": "system", "cmd": ["obuntu-toggle", "nightlight"], "sync": True, "desc": "toggle nightlight"},
    "toggle_dnd": {"group": "system", "cmd": ["obuntu-toggle", "presentation"], "sync": True, "desc": "toggle do-not-disturb"},
    "clipboard_history": {"group": "system", "cmd": ["obuntu-clipboard", "pick"], "desc": "open clipboard history"},
    "screenshot_region": {"group": "system", "cmd": ["obuntu-capture", "region"], "hide_hud": True, "desc": "capture screenshot region"},
    "screenshot_monitor": {"group": "system", "cmd": ["obuntu-capture", "monitor"], "hide_hud": True, "sync": True, "desc": "capture monitor screenshot"},
    "ai_hub": {"group": "system", "cmd": ["obuntu-ai", "panel"], "desc": "open Obuntu AI Hub"},
    "wifi_settings": {"group": "system", "cmd": ["obuntu-setup", "network"], "desc": "open Wi-Fi & VPN settings"},
    "audio_settings": {"group": "system", "cmd": ["obuntu-setup", "audio"], "desc": "open audio settings"},
    "bluetooth_settings": {"group": "system", "cmd": ["obuntu-setup", "bluetooth"], "desc": "open Bluetooth settings"},
}


def list_recipes_for_window(active_class: str) -> list[str]:
    """Returns compact relevant recipe names for the current active window plus core system recipes."""
    grp = window_group(active_class)
    names = [k for k, v in RECIPES.items() if v["group"] == grp]
    core_sys = ["web_search", "toggle_nightlight", "toggle_dnd", "clipboard_history", "screenshot_region", "ai_hub"]
    for c in core_sys:
        if c not in names:
            names.append(c)
    return names


def match_recipe_goal(goal: str, active_class: str = "") -> dict[str, str] | None:
    """
    Matches unambiguous single-step intents to a built-in recipe so they execute
    deterministically in 0ms without invoking any LLM.
    Never matches multi-step conjunctions, vague phrases like 'look up', or
    browser shortcuts when a non-browser window is focused.
    """
    raw = goal.strip().rstrip(".!?")
    low = raw.lower()
    if not raw or MULTISTEP_RE.search(raw):
        return None
    grp = window_group(active_class)

    # Explicit web search (works from anywhere)
    m = re.fullmatch(
        r"(?:search(?:\s+the)?\s+(?:web|internet|online|google|ddg|duckduckgo)\s+for|web\s+search(?:\s+for)?)\s+(.+)",
        raw,
        flags=re.IGNORECASE,
    )
    if m:
        q = m.group(1).strip()
        if q:
            return {"recipe": "web_search", "arg": q, "say": f"Searching web for {q[:45]}"}

    # Obuntu system helpers (safe anywhere)
    sys_exact: list[tuple[tuple[str, ...], str, str]] = [
        (("toggle nightlight", "nightlight", "night light", "toggle night light"), "toggle_nightlight", "Toggling nightlight"),
        (("toggle dnd", "do not disturb", "toggle do not disturb", "silence notifications", "mute notifications"), "toggle_dnd", "Toggling do-not-disturb"),
        (("clipboard history", "open clipboard", "show clipboard", "clipboard"), "clipboard_history", "Opening clipboard history"),
        (("take a screenshot", "take screenshot", "screenshot", "capture screen"), "screenshot_monitor", "Capturing monitor screenshot"),
        (("screenshot region", "capture region", "snip screen"), "screenshot_region", "Capturing screen region"),
        (("open wifi settings", "wifi settings", "wi-fi settings", "network settings"), "wifi_settings", "Opening Wi-Fi settings"),
        (("open audio settings", "audio settings", "sound settings"), "audio_settings", "Opening audio settings"),
        (("open bluetooth settings", "bluetooth settings"), "bluetooth_settings", "Opening Bluetooth settings"),
    ]
    for phrases, rname, say in sys_exact:
        if low in phrases:
            return {"recipe": rname, "arg": "", "say": say}

    # Browser recipes — strictly require a focused browser window!
    if grp == "browser":
        br_exact: list[tuple[tuple[str, ...], str, str]] = [
            (("new tab", "open new tab", "open a new tab", "open a new browser tab"), "new_tab", "Opening new tab"),
            (("close tab", "close this tab", "close current tab"), "close_tab", "Closing current tab"),
            (("reopen tab", "reopen closed tab", "undo close tab"), "reopen_tab", "Reopening closed tab"),
            (("reload", "reload page", "refresh", "refresh page"), "reload", "Reloading page"),
            (("go back", "browser back", "previous page"), "back", "Navigating back"),
            (("go forward", "browser forward", "next page"), "forward", "Navigating forward"),
            (("next tab", "switch to next tab"), "next_tab", "Switching to next tab"),
            (("previous tab", "prev tab", "switch to previous tab"), "prev_tab", "Switching to previous tab"),
        ]
        for phrases, rname, say in br_exact:
            if low in phrases:
                return {"recipe": rname, "arg": "", "say": say}

        m_find = re.fullmatch(r"(?:find|search)\s+(?:on|in)\s+(?:this\s+)?page\s+(?:for\s+)?(.+)", raw, flags=re.IGNORECASE)
        if m_find:
            q = m_find.group(1).strip()
            if q:
                return {"recipe": "find_in_page", "arg": q, "say": f"Finding '{q[:40]}' on page"}

    if grp == "files":
        if low in ("show hidden files", "hide hidden files", "toggle hidden files"):
            return {"recipe": "toggle_hidden", "arg": "", "say": "Toggling hidden files"}
        if low in ("go up", "parent folder", "parent directory"):
            return {"recipe": "parent_dir", "arg": "", "say": "Going to parent folder"}

    return None


def _spawn_detached(cmd: list[str]) -> bool:
    """Launches a detached desktop helper via Hyprland `exec` (or double-forked shell) leaving zero zombies."""
    ok, _ = hypr_dispatch(f"exec {shlex.join(cmd)}")
    if ok:
        return True
    try:
        r = subprocess.run(
            ["bash", "-c", 'nohup "$@" >/dev/null 2>&1 &', "_", *cmd],
            capture_output=True,
            timeout=2,
        )
        return r.returncode == 0
    except Exception:
        return False


def run_recipe(
    name: str,
    arg: str,
    active_class: str,
    actuator: WaylandActuator,
    *,
    expected_window_addr: str = "",
    hud: Any = None,
) -> tuple[bool, str]:
    key = re.sub(r"[\s-]+", "_", (name or "").strip().lower())
    spec = RECIPES.get(key)
    if not spec:
        return False, f"unknown recipe '{name}' (available: {', '.join(list_recipes_for_window(active_class)[:10])})"

    req_group = spec["group"]
    if req_group != "system" and window_group(active_class) != req_group:
        return False, f"recipe '{key}' requires a {req_group} window (active: '{active_class or 'none'}')"

    clean_arg = re.sub(r"[\r\n]+", " ", (arg or "")).strip()

    if spec.get("kind") == "web_search":
        if not clean_arg:
            return False, "web_search recipe requires a search query in text"
        url = f"https://duckduckgo.com/?q={urllib.parse.quote_plus(clean_arg)}"
        return actuator.open_url(url)

    if spec.get("http_only") and clean_arg:
        low_a = clean_arg.lower()
        head = low_a.split("/", 1)[0]
        if ("://" in low_a and not low_a.startswith(("http://", "https://"))) or (
            ":" in head and not low_a.startswith(("http://", "https://")) and not re.match(r"^[a-z0-9.-]+:\d+$", head)
        ):
            return False, f"blocked non-HTTP URL scheme in recipe '{key}': {clean_arg[:40]}"

    if "cmd" in spec:
        cmd = list(spec["cmd"])
        if actuator.dry_run:
            return True, f"[dry-run] recipe:{key} ({' '.join(cmd)})"
        if not shutil.which(cmd[0]):
            return False, f"helper '{cmd[0]}' not installed"
        if spec.get("hide_hud") and hud is not None:
            hud.hide_for_capture(True)
        try:
            if spec.get("sync"):
                r = subprocess.run(cmd, capture_output=True, text=True, timeout=6)
                if r.returncode != 0:
                    err = (r.stderr or r.stdout or "helper exited non-zero").strip()[:120]
                    return False, f"recipe {key} failed: {err}"
                return True, f"ran recipe {key}"
            ok_sp = _spawn_detached(cmd)
            if not ok_sp:
                return False, f"failed to launch helper for recipe {key}"
            time.sleep(0.30)
            return True, f"ran recipe {key}"
        finally:
            if spec.get("hide_hud") and hud is not None and spec.get("sync"):
                hud.hide_for_capture(False)

    if "key" in spec:
        if not actuator.dry_run and actuator.window_changed(expected_window_addr):
            return False, "active window changed before recipe shortcut — aborted safely"
        ok, msg = actuator.press_key(spec["key"])
        if not ok:
            return False, msg
        if clean_arg and spec.get("type_arg"):
            if not actuator.dry_run:
                time.sleep(0.14)
            ok2, msg2 = actuator.type_text(
                clean_arg,
                expected_window_addr=expected_window_addr,
                submit=bool(spec.get("submit", False)),
            )
            if not ok2:
                return False, msg2
            return True, f"ran recipe {key} ({msg2})"
        return True, f"ran recipe {key} ({msg})"

    return False, f"recipe '{key}' has no executable action"
