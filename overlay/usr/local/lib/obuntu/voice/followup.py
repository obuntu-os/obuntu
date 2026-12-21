"""Multi-turn follow-ups for the fast command path ("a bit more", "again", "undo that", "the other way").

The decision model reads one sentence at a time, so a bare follow-up means nothing to it. This module
remembers the last action the fast path ran and resolves a short follow-up against it: repeat it, or run
its opposite. Pure and deterministic; Experimental.

Safety: only for reversible actions (ai.cascade.risk_tier), only within a short window, only when the
WHOLE sentence is a follow-up phrase (extra words = not a follow-up), and never for anything that closes,
locks, wipes or reads the screen. A follow-up that cannot be resolved returns None and the normal path
(model, rules, LLM) takes over.
"""
from __future__ import annotations

import re
import time
from typing import Any

WINDOW_S = 90.0

_LEAD = r"(?:(?:ok(?:ay)?|and|yes|yeah|now|no|hmm|so)[, ]+)?"
_TAIL = r"(?:\s+(?:please|now|thanks|thank you))?"
_REPEAT = re.compile(rf"^{_LEAD}(?:(?:do|say)\s+)?(?:(?:that|it)\s+)?(?:again|once more|one more time|(?:a )?(?:bit|little|little bit|touch) "
                     rf"(?:more|further|higher|louder)|(?:some |even |a lot )?more|keep going|same again|and again|further|go on|"
                     rf"(?:twice|two more times))(?:\s+(?:and|then))?{_TAIL}$", re.I)
_REVERSE = re.compile(rf"^{_LEAD}(?:undo(?: that| it)?|(?:the )?other way(?: round)?|go back|back (?:down|up)|take (?:that|it) back|revert(?: that)?|"
                      rf"(?:(?:a )?(?:bit|little|little bit|touch) )?less|not so much|that(?:'s| is) too (?:much|far|high|low)|too (?:much|far)|"
                      rf"(?:a )?(?:bit|little) (?:lower|quieter|softer|dimmer|back)|reverse(?: that)?|opposite){_TAIL}$", re.I)
_INVERSE = {"up": "down", "down": "up", "on": "off", "off": "on", "mute": "unmute", "unmute": "mute", "play": "pause",
            "pause": "play", "next": "previous", "previous": "next", "dark": "light", "light": "dark", "toggle": "toggle"}


def is_followup(text: str) -> str:
    """'repeat' | 'reverse' | '' for a whole-sentence follow-up phrase."""
    t = re.sub(r"[^\w\s']", " ", (text or "").lower())
    t = re.sub(r"\s+", " ", t).strip()
    if not t or len(t.split()) > 7:
        return ""
    if _REVERSE.match(t):
        return "reverse"
    if _REPEAT.match(t):
        return "repeat"
    return ""


def _repeatable(a: dict[str, Any], slots: dict[str, Any]) -> bool:
    spec = a.get("slots") or {}
    return "dir" in spec or (a.get("id") == "os.media" and slots.get("cmd") in ("next", "previous"))


def _invert(a: dict[str, Any], slots: dict[str, Any]) -> dict[str, Any] | None:
    out: dict[str, Any] = {}
    changed = False
    for k, v in slots.items():
        spec = (a.get("slots") or {}).get(k) or {}
        inv = _INVERSE.get(str(v))
        if spec.get("enum") and inv in spec["enum"]:
            out[k] = inv
            changed = True
        else:
            out[k] = v
    return out if changed else None


def resolve(prev: dict[str, Any] | None, text: str, actions: dict[str, dict[str, Any]],
            now: float | None = None) -> dict[str, Any] | None:
    """prev = what the fast path last ran: {"action_id", "slots", "t"}. Returns a quick action or None."""
    kind = is_followup(text)
    if not kind or not prev:
        return None
    if (time.monotonic() if now is None else now) - float(prev.get("t", 0)) > WINDOW_S:
        return None
    a = actions.get(str(prev.get("action_id", "")))
    if not a or a.get("safety") != "safe":
        return None
    try:
        from ai import cascade
        if cascade.risk_tier(a) != "reversible":
            return None
    except Exception:  # noqa: BLE001
        return None
    slots = dict(prev.get("slots") or {})
    if kind == "repeat":
        if not _repeatable(a, slots):
            return None
    else:
        slots = _invert(a, slots)
        if slots is None:
            return None
    from voice import s1
    argv = s1.resolve_argv(a, slots)
    if not argv or any("{" in t for t in argv):
        return None
    return {"type": "quick", "argv": argv, "say": str(a.get("label") or "Done")[:80], "via": "s1-followup",
            "action_id": a["id"], "p": 1.0, "tier": "reversible", "slots": slots, "followup": kind}
