"""Change of plan while Pilot is working.

People change their minds mid-request: "message Sam ... actually, scrap that", "no, Priya
instead", "make it Friday, not Thursday", "and also book the room". Voice, the Pilot panel and
`obuntu-computer pilot amend|cancel` post those here; the running task picks them up between
actions (Pilot loop) and between steps (planner), then stops or re-plans from where it is.

It also tells the planner when the person is still talking (voice session open and speech in the
last few seconds), so a task that started early holds before anything irreversible (writing and
sending the message, buying, posting) until they have finished.

Files ($XDG_RUNTIME_DIR/obuntu/computer/, 0700 dir):
  amend.jsonl      {"id", "ts", "text", "kind": "cancel"|"amend"} one per line
  amend.cursor     id of the last one a task consumed
  speaking.json    {"open": bool, "last_speech": ts} written by the voice session
"""
from __future__ import annotations

import json
import os
import pathlib
import re
import time
import uuid
from typing import Any

from . import RUNTIME_DIR

AMEND = pathlib.Path(RUNTIME_DIR) / "amend.jsonl"
CURSOR = pathlib.Path(RUNTIME_DIR) / "amend.cursor"
SPEAKING = pathlib.Path(RUNTIME_DIR) / "speaking.json"
HOLD_AFTER_SPEECH_S = 2.5

# Set by the planner while it runs a step, so the Pilot loop hands control back for a re-plan
# instead of folding the change into the current step.
IN_PLAN = False

_CANCEL_RE = re.compile(
    r"^(?:no[,. ]+|wait[,. ]+|actually[,. ]+|oh[,. ]+|hold on[,. ]+)*"
    r"(?:scrap (?:that|it|this)|cancel (?:that|it|this|everything)?|forget (?:it|that|about it)|"
    r"never ?mind|stop (?:that|it|everything|doing that)?|don'?t (?:do|bother|send) (?:that|it)|"
    r"abort|leave it)[.! ]*$", re.I)
_AMEND_HINT_RE = re.compile(
    r"^(?:no\b|wait\b|actually\b|instead\b|sorry\b|oh\b|hold on\b|change\b|make (?:it|that)\b|not\b|"
    r"rather\b|correction\b|and also\b|also\b|oh and\b|plus\b|but\b)|\binstead\b|\bnot \w+ but\b", re.I)


def classify(text: str) -> str:
    """'cancel' (scrap the task), 'amend' (change or add to it) or 'new' (a separate request)."""
    t = (text or "").strip()
    if not t:
        return "new"
    if _CANCEL_RE.match(t):
        return "cancel"
    if _AMEND_HINT_RE.search(t):
        return "amend"
    return "new"


def post(text: str, kind: str | None = None) -> dict[str, Any]:
    kind = kind or classify(text)
    if kind not in ("cancel", "amend"):
        kind = "amend"
    item = {"id": uuid.uuid4().hex[:12], "ts": time.time(), "text": (text or "").strip()[:500], "kind": kind}
    AMEND.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    with AMEND.open("a") as f:
        f.write(json.dumps(item) + "\n")
    return item


def _read_all() -> list[dict[str, Any]]:
    try:
        return [json.loads(line) for line in AMEND.read_text().splitlines() if line.strip()]
    except (OSError, ValueError):
        return []


def _cursor() -> str:
    try:
        return CURSOR.read_text().strip()
    except OSError:
        return ""


def pending(since: float = 0.0) -> list[dict[str, Any]]:
    """Unconsumed changes (newer than `since`, the task's start), without consuming them."""
    items = _read_all()
    cur = _cursor()
    if cur:
        ids = [i.get("id") for i in items]
        items = items[ids.index(cur) + 1:] if cur in ids else items
    return [i for i in items if float(i.get("ts", 0)) >= since]


def take(since: float = 0.0) -> list[dict[str, Any]]:
    items = pending(since)
    if items:
        CURSOR.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        tmp = CURSOR.with_suffix(".tmp")
        tmp.write_text(items[-1]["id"])
        os.replace(tmp, CURSOR)
    return items


def task_start_time() -> float:
    """When the request was made: voice sets OBUNTU_PILOT_SINCE as it launches Pilot, so a change
    said while Pilot is still starting up is kept."""
    try:
        return float(os.environ.get("OBUNTU_PILOT_SINCE") or 0) or time.time()
    except ValueError:
        return time.time()


def clear(before: float | None = None) -> None:
    """A new task starts with a clean slate: changes older than `before` never leak into it."""
    before = task_start_time() if before is None else before
    old = [i for i in _read_all() if float(i.get("ts", 0)) < before]
    if old:
        CURSOR.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        tmp = CURSOR.with_suffix(".tmp")
        tmp.write_text(old[-1]["id"])
        os.replace(tmp, CURSOR)


def set_speaking(open_: bool, last_speech: float | None = None) -> None:
    try:
        SPEAKING.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        tmp = SPEAKING.with_suffix(".tmp")
        tmp.write_text(json.dumps({"open": bool(open_), "last_speech": last_speech or time.time()}))
        os.replace(tmp, SPEAKING)
    except OSError:
        pass


def still_speaking(now: float | None = None) -> bool:
    """True while a voice session is open and the person spoke in the last few seconds."""
    try:
        d = json.loads(SPEAKING.read_text())
    except (OSError, ValueError):
        return False
    now = now or time.time()
    return bool(d.get("open")) and now - float(d.get("last_speech", 0)) < HOLD_AFTER_SPEECH_S


def task_running() -> bool:
    try:
        rows = json.loads((pathlib.Path(RUNTIME_DIR) / "tasks" / "index.json").read_text())
    except (OSError, ValueError):
        return False
    return any(isinstance(r, dict) and r.get("status") in ("running", "paused", "needs_you", "handoff", "needs_foreground")
               for r in rows if isinstance(rows, list))
