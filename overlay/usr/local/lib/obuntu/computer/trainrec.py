"""Opt-in "Help train Obuntu's model": local recordings of Pilot / MCP sessions on Obuntu's OWN UI.

Off by default. When the person turns it on (AI Hub > Usage & tools > Privacy, or
`obuntu-computer training on`), each Pilot or MCP action whose target is an Obuntu shell control
(top bar, dock, panels, menus: elements from `qs -p shell.qml ipc call ui describe`, source "obuntu-ui") is
kept with the Obuntu controls on screen at that moment and whether it worked.

Never kept: screenshots, anything from other apps (their elements, text, window titles), the
clipboard, the task's wording, text typed into password or key fields. Names and details go
through the PII redactor. Files live in ~/.local/share/obuntu/training/ (0700/0600), are never
uploaded, and `obuntu-computer training delete` removes them all.

Episodes use the Gym's trajectory schema (tools/gym/recorder.py, obuntu-gym-traj/1): one JSON
line per session with steps [{n, obs: {elements, tiers}, action, result}] and a verdict, so the
same trainer reads both. Real-use episodes are marked dataset_split "real-unverified": no
checker judged them.
"""
from __future__ import annotations

import json
import os
import pathlib
import re
import secrets
import time
from typing import Any

SCHEMA = "obuntu-gym-traj/1"
OBS_KEYS = ("id", "role", "name", "value", "source", "focused", "checked", "editable")
MAX_ELEMENTS = 80
MAX_STEPS = 60
# Never record Notification Center previews or any control naming confidential chat/mail/password apps.
_EXCLUDED_RE = re.compile(
    r"\b(microsoft\s+teams|teams\.microsoft\.com|teams\.live\.com|teams\.cloud\.microsoft|"
    r"obuntu-webapp-teams|teams-for-linux|teams|slack|discord|whatsapp|telegram|signal|"
    r"outlook|thunderbird|gmail|protonmail|fastmail|bitwarden|1password|keepass|lastpass|"
    r"notification\s+from|notifycenter|obuntu-notify)\b",
    re.IGNORECASE,
)
_EXCLUDED_NS = ("obuntu-notify", "notify", "notifications", "mako", "lock", "hyprlock")


def _cfg_path() -> pathlib.Path:
    return pathlib.Path(os.environ.get("XDG_CONFIG_HOME", pathlib.Path.home() / ".config")) / "obuntu" / "ai-training.json"


def data_dir() -> pathlib.Path:
    return pathlib.Path(os.environ.get("XDG_DATA_HOME", pathlib.Path.home() / ".local/share")) / "obuntu" / "training"


def episodes_path() -> pathlib.Path:
    return data_dir() / "real.jsonl"


def enabled() -> bool:
    try:
        return bool(json.loads(_cfg_path().read_text()).get("enabled", False))
    except (OSError, ValueError, AttributeError):
        return False


def set_enabled(on: bool) -> None:
    p = _cfg_path()
    p.parent.mkdir(parents=True, exist_ok=True)
    tmp = p.with_suffix(".tmp")
    tmp.write_text(json.dumps({"enabled": bool(on), "changed": time.strftime("%Y-%m-%dT%H:%M:%S")}) + "\n")
    os.chmod(tmp, 0o600)
    os.replace(tmp, p)


def _redact(text: Any, limit: int) -> str:
    s = str(text or "")
    try:
        from ai import providers as ap  # type: ignore
        s = ap.redact_text(s)
    except Exception:
        pass
    return s[:limit]


def _el_dict(e: Any) -> dict[str, Any]:
    return e.to_dict() if hasattr(e, "to_dict") else dict(e or {})


def is_obuntu(e: Any) -> bool:
    return bool(e) and _el_dict(e).get("source") == "obuntu-ui"


def is_excluded(e: Any) -> bool:
    """True for notification surfaces or any control carrying chat/Teams/mail/password-manager content."""
    d = _el_dict(e)
    for key in ("ns", "window", "surface", "app", "panel"):
        val = str(d.get(key) or "").lower()
        if val and any(tok in val for tok in _EXCLUDED_NS):
            return True
    for key in ("name", "value", "app", "window", "surface"):
        val = str(d.get(key) or "")
        if val and _EXCLUDED_RE.search(val):
            return True
    return False


def compact(e: Any) -> dict[str, Any]:
    """The Gym's compact element (recorder OBS_KEYS + rect [x, y, w, h]); redacted; never a sensitive value."""
    d = _el_dict(e)
    out: dict[str, Any] = {}
    for k in OBS_KEYS:
        v = d.get(k)
        if v in ("", None, False):
            continue
        if k == "value" and d.get("sensitive"):
            continue
        out[k] = _redact(v, 80) if k in ("name", "value") else v
    if d.get("sensitive"):
        out["sensitive"] = True
    r = d.get("rect") or {}
    out["rect"] = [int(r.get("x", 0)), int(r.get("y", 0)), int(r.get("w", 0)), int(r.get("h", 0))]
    return out


def _mirrors_title(name: str, titles: list[str]) -> bool:
    """The top bar shows the focused window's title, task bars and menus list app names: an
    Obuntu control whose text carries a window title is the other app's text, not ours."""
    n = (name or "").strip().lower()
    if not n:
        return False
    for t in titles:
        t = (t or "").strip().lower()
        if len(t) >= 4 and (t in n or (len(n) >= 6 and n in t)):
            return True
    return False


def titles_of(state: Any) -> list[str]:
    """Every window title on screen (to keep them OUT of recordings)."""
    out = [str((getattr(state, "active_window", None) or {}).get("title", ""))]
    out += [str(w.get("title", "")) for w in (getattr(state, "windows", None) or [])]
    return [t for t in out if t]


def obuntu_obs(elements: list[Any], titles: list[str] | None = None) -> dict[str, Any]:
    """Only Obuntu's own controls: no app elements, no window titles, no OCR, no clipboard, no notifications/chat."""
    titles = titles or []
    els = [compact(e) for e in elements
           if is_obuntu(e) and not is_excluded(e) and not _mirrors_title(_el_dict(e).get("name", ""), titles)]
    return {"elements": els[:MAX_ELEMENTS], "tiers": ["obuntu-ui"]}


class SessionRecorder:
    """One Pilot task or MCP session. Does nothing unless the setting is on; keeps only steps
    whose target is an Obuntu control."""

    def __init__(self, source: str) -> None:
        self.source = source if source in ("pilot", "mcp") else "agent"
        self.on = enabled()
        self.id = time.strftime("%Y%m%d-%H%M%S-") + secrets.token_hex(3)
        self.steps: list[dict[str, Any]] = []
        self.dropped = 0

    def step(self, elements: list[Any], action: dict[str, Any], target: Any, ok: bool, detail: str = "",
             titles: list[str] | None = None) -> bool:
        """True when the step was kept (setting on and the target is an Obuntu control).
        titles: the window titles on screen; controls that show one are left out."""
        if not self.on:
            return False
        titles = titles or []
        if not is_obuntu(target) or is_excluded(target) or len(self.steps) >= MAX_STEPS \
                or _mirrors_title(_el_dict(target).get("name", ""), titles):
            self.dropped += 1
            return False
        t = compact(target)
        act: dict[str, Any] = {"type": str(action.get("type") or action.get("kind") or "action")[:24],
                               "target": {k: t[k] for k in ("id", "role", "name", "rect") if k in t}}
        if action.get("text") and not _el_dict(target).get("sensitive"):
            act["text"] = _redact(action["text"], 120)
        if action.get("keys"):
            act["keys"] = str(action["keys"])[:40]
        if _mirrors_title(str(act.get("text", "")), titles):
            act.pop("text", None)
        self.steps.append({"n": len(self.steps) + 1, "obs": obuntu_obs(elements, titles), "action": act,
                           "result": {"ok": bool(ok), "detail": _redact(detail, 240)}})
        return True

    def finish(self) -> dict[str, Any] | None:
        if not self.on or not self.steps:
            return None
        rec = {"schema": SCHEMA, "id": f"real/{self.source}/{self.id}", "run": self.id, "source": f"real-{self.source}",
               "dataset_split": "real-unverified", "task": "", "family": "obuntu-ui", "task_split": "real",
               "goal": "", "steps": self.steps, "final_obs": None,
               "verdict": {"passed": None, "score": None, "detail": "real use on this computer; not checked"},
               "recorded": time.strftime("%Y-%m-%dT%H:%M:%S")}
        d = data_dir()
        d.mkdir(parents=True, exist_ok=True)
        os.chmod(d, 0o700)
        p = episodes_path()
        fd = os.open(p, os.O_WRONLY | os.O_CREAT | os.O_APPEND | getattr(os, "O_NOFOLLOW", 0), 0o600)
        with os.fdopen(fd, "a", encoding="utf-8") as f:
            f.write(json.dumps(rec, separators=(",", ":"), ensure_ascii=False) + "\n")
        self.steps = []
        return rec


def episodes(limit: int = 0) -> list[dict[str, Any]]:
    try:
        rows = [json.loads(x) for x in episodes_path().read_text(encoding="utf-8").splitlines() if x.strip()]
    except (OSError, ValueError):
        return []
    return rows[-limit:] if limit else rows


def status() -> dict[str, Any]:
    rows = episodes()
    size = episodes_path().stat().st_size if episodes_path().is_file() else 0
    return {"enabled": enabled(), "episodes": len(rows), "steps": sum(len(r.get("steps", [])) for r in rows),
            "bytes": size, "folder": str(data_dir()), "uploaded": False,
            "recent": [{"id": r.get("id"), "recorded": r.get("recorded"), "source": r.get("source"),
                        "steps": len(r.get("steps", [])),
                        "actions": [f"{s['action'].get('type')} {s['action'].get('target', {}).get('name', '')}"[:60]
                                    for s in r.get("steps", [])[:5]]}
                       for r in rows[-8:][::-1]]}


def delete_all() -> int:
    n = len(episodes())
    d = data_dir()
    if d.is_dir():
        for p in d.iterdir():
            if p.is_file() or p.is_symlink():
                p.unlink(missing_ok=True)
    return n
