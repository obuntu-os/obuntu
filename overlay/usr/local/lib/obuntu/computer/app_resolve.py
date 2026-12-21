"""Make `open_app` understand what the model meant.

Models (ours, and generic VLMs such as qwen3-vl) often emit `{"action": "open_app", "say": "Opening the
browser"}` with no target, or name a setting ("dark mode", "bluetooth") or an action inside an app as if
it were an app. Before this module the Pilot answered all of those with "could not find an app called
''". Here we:

* recover a missing target from the `say` text ("Opening the browser" -> "browser");
* recognise when the "app" is really a setting and tell the model which `set` capability to use;
* give the model a corrective message for in-app actions ("use the open <app> window") instead of a dead end.
"""
from __future__ import annotations

import re
from typing import Any, Iterable

_OPEN_RE = re.compile(r"^\s*(?:i(?:'m| am)\s+)?(?:open(?:ing)?|launch(?:ing)?|start(?:ing)?|switch(?:ing)? to|go(?:ing)? to)\s+(?P<rest>.+?)\s*[.!]*\s*$", re.I)
_LEAD = re.compile(r"^(?:the|a|an|my|your|up)\s+", re.I)
_TRAIL = re.compile(r"\s+(?:app|application|program|window)$", re.I)
_GENERIC = {"", "app", "the app", "an app", "application", "it", "that", "this", "program", "window"}
_STOP = {"the", "a", "an", "to", "on", "off", "my", "of", "in", "for", "and", "turn", "set", "make", "change",
         "switch", "settings", "setting", "toggle", "enable", "disable", "show", "hide", "open", "opening", "page",
         "panel", "app", "please", "up", "down"}


def infer_app_target(say: str) -> str:
    """'Opening the browser' -> 'browser'; 'Opening the app' -> '' (nothing usable)."""
    m = _OPEN_RE.match(str(say or ""))
    if not m:
        return ""
    t = m.group("rest").strip()
    for _ in range(2):
        t = _LEAD.sub("", t)
    t = _TRAIL.sub("", t).strip()
    return "" if t.lower() in _GENERIC else t


def _words(text: str) -> set[str]:
    return {w for w in re.findall(r"[a-z0-9]+", text.lower()) if w not in _STOP and len(w) > 1}


def setting_matches(target: str, capabilities: Iterable[dict[str, Any]] | None = None, limit: int = 3) -> list[str]:
    """Settable capability ids that the words of `target` point at ("dark mode" -> appearance.mode)."""
    words = _words(target)
    if not words:
        return []
    if capabilities is None:
        try:
            from system import agent_api  # type: ignore
            capabilities = agent_api.list_capabilities()
        except Exception:
            return []
    scored = []
    for c in capabilities:
        if not c.get("settable"):
            continue
        cid = str(c.get("id", ""))
        if cid.startswith("apps.") and "default" not in str(target).lower():
            continue  # "firefox"/"terminal" are apps; only "default browser" etc. means apps.default_*
        hay = _words(cid.replace(".", " ").replace("_", " ") + " " + str(c.get("description", "")))
        id_words = _words(cid.replace(".", " ").replace("_", " "))
        hit = words & hay
        if not hit:
            continue
        # the id itself must match, or (2+ words) every word must be explained by the description:
        # "terminal" alone must not hit appearance.theme just because its description mentions terminals
        if not (words & id_words) and not (hit == words and len(words) >= 2):
            continue
        scored.append((len(words & id_words) * 2 + len(hit), cid))
    scored.sort(key=lambda s: (-s[0], s[1]))
    return [cid for _, cid in scored[:limit]]


def setting_hint(target: str, capabilities: Iterable[dict[str, Any]] | None = None) -> str:
    """Corrective feedback for the model when an "app" is really a setting; '' if it is not."""
    ids = setting_matches(target, capabilities)
    if not ids:
        return ""
    return (f"'{target}' is a setting, not an app: use "
            f'{{"action":"set","capability":"{ids[0]}","value":...}}'
            + (f" (or {', '.join(ids[1:])})" if len(ids) > 1 else ""))


def not_an_app_message(target: str, windows: list[dict[str, Any]] | None = None,
                       capabilities: Iterable[dict[str, Any]] | None = None) -> str:
    """What to tell the model when `target` is not an installed app."""
    if not str(target or "").strip():
        return ('open_app needs "target": the app name (e.g. "firefox", "files", "settings"). '
                "For a setting use the set action; for something inside an open app, act in that window.")
    hint = setting_hint(target, capabilities)
    if hint:
        return hint
    open_names = sorted({str(w.get("class") or "").strip() for w in (windows or []) if w.get("class")})[:6]
    tail = f" Open windows: {', '.join(open_names)}." if open_names else ""
    return (f"no installed app called '{target}'. If it is something to do inside an app, focus that app "
            f"(focus_window) and use its menus or buttons; if it is a setting, use the set action.{tail}")
