"""Who is in control of the computer: one clear owner at a time, sticky.

$XDG_RUNTIME_DIR/obuntu/computer/control.json (0600):
    {"owner": "pilot" | "user" | "<tool name>", "since": ts, "reason": "...", "pid": int,
     "yielded_by": int (owner=user: the Pilot process that handed over), "previous": {...}}

Rules
  * Control only changes by an explicit act: the person takes over (deliberate input or the
    Take over button), Pilot hands over because it needs the person ("Something needs you"),
    or the person hands back. Nothing resumes or aborts on a timer.
  * Pilot never fights for control: while anyone else holds it, Pilot does nothing and shows
    "Waiting: <owner> is in control".
  * Tools that act on the screen (macro playback, the macro recorder, voice/MCP primitives via
    `obuntu-computer`) take the lock while they act and give it back afterwards; if Pilot or
    another tool holds it they wait. The person never waits for themselves: owner "user" only
    blocks Pilot.
  * A record whose process has gone away is stale and ignored, so a crash never locks anyone out.
"""
from __future__ import annotations

import json
import os
import time
from typing import Any, Callable

from . import RUNTIME_DIR, get_runtime_dir

CONTROL_PATH = RUNTIME_DIR / "control.json"
PILOT = "pilot"
USER = "user"

FRIENDLY = {PILOT: "Pilot", USER: "You", "macro-recorder": "The macro recorder", "macro": "A macro",
            "voice": "Voice control", "mcp": "An AI agent (MCP)", "obuntu-computer": "A computer-control command"}


def friendly(owner: str) -> str:
    return FRIENDLY.get(owner, owner.replace("-", " ").strip().capitalize() or "Someone")


def _alive(pid: Any) -> bool:
    try:
        pid = int(pid)
    except (TypeError, ValueError):
        return False
    if pid <= 0:
        return False
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return True


def _valid(rec: dict[str, Any] | None) -> dict[str, Any] | None:
    """Drops stale records (their process is gone), falling back to the record they replaced."""
    depth = 0
    while rec and depth < 6:
        depth += 1
        owner = rec.get("owner")
        if owner == USER:
            yb = rec.get("yielded_by")
            if yb is None or _alive(yb):  # set by hand (sticky) or the Pilot run is still there
                return rec
        elif _alive(rec.get("pid")):
            return rec
        rec = rec.get("previous") if isinstance(rec.get("previous"), dict) else None
    return None


def read() -> dict[str, Any] | None:
    """The current, live owner record, or None when nobody holds control."""
    try:
        rec = json.loads(CONTROL_PATH.read_text())
    except Exception:
        return None
    return _valid(rec if isinstance(rec, dict) else None)


def _write(rec: dict[str, Any] | None) -> None:
    get_runtime_dir()
    if rec is None:
        CONTROL_PATH.unlink(missing_ok=True)
        return
    tmp = CONTROL_PATH.with_suffix(".tmp")
    tmp.write_text(json.dumps(rec) + "\n")
    os.chmod(tmp, 0o600)
    os.replace(tmp, CONTROL_PATH)


def owner() -> str:
    rec = read()
    return str(rec.get("owner")) if rec else ""


def status_line(rec: dict[str, Any] | None = None) -> str:
    rec = rec if rec is not None else read()
    if not rec:
        return "Nobody is controlling the computer."
    o = rec.get("owner", "")
    if o == USER:
        return "You're in control. Hand back when ready."
    if o == PILOT:
        return "Pilot is in control."
    return f"{friendly(o)} is in control."


def blocks(rec: dict[str, Any] | None, me: str, pid: int | None = None) -> bool:
    """Would `me` have to wait for `rec`'s owner?"""
    if not rec:
        return False
    pid = os.getpid() if pid is None else pid
    o = rec.get("owner")
    if o == me and (me == USER or int(rec.get("pid") or 0) == pid):
        return False
    if o == USER and me != PILOT:
        return False                 # the person's own tools (voice, recorder) never wait for them
    if o == USER and me == PILOT:
        return True
    return True


def acquire(me: str, reason: str = "", *, wait: bool = True, timeout_s: float | None = None,
            should_stop: Callable[[], bool] | None = None, on_wait: Callable[[dict[str, Any]], None] | None = None,
            poll_s: float = 0.25, sleep: Callable[[float], None] = time.sleep) -> bool:
    """Take control as `me`. Waits (no timeout unless given) while someone else holds it."""
    t0 = time.monotonic()
    told = False
    while True:
        cur = read()
        if not blocks(cur, me):
            rec = {"owner": me, "since": time.time(), "reason": reason[:160], "pid": os.getpid()}
            if cur and not (cur.get("owner") == me and int(cur.get("pid") or 0) == os.getpid()):
                rec["previous"] = {k: v for k, v in cur.items()}
            elif cur and cur.get("previous"):
                rec["previous"] = cur["previous"]
            _write(rec)
            return True
        if not wait or (should_stop and should_stop()):
            return False
        if timeout_s is not None and time.monotonic() - t0 > timeout_s:
            return False
        if on_wait and not told:
            on_wait(cur or {})
            told = True
        sleep(poll_s)


def release(me: str) -> None:
    """Give control back: restores whoever held it before (if still around), else nobody."""
    try:
        rec = json.loads(CONTROL_PATH.read_text())
    except Exception:
        return
    if not isinstance(rec, dict):
        return
    mine = (rec.get("owner") == me and int(rec.get("pid") or 0) == os.getpid()) or \
           (me == PILOT and rec.get("owner") == USER and int(rec.get("yielded_by") or 0) == os.getpid())
    if not mine:
        return
    prev = rec.get("previous") if isinstance(rec.get("previous"), dict) else None
    prev = _valid(prev)
    if prev and prev.get("owner") == PILOT and int(prev.get("pid") or 0) == os.getpid():
        prev = _valid(prev.get("previous")) if isinstance(prev.get("previous"), dict) else None
    _write(prev)


def yield_to_user(reason: str) -> None:
    """Pilot hands control to the person (they took over, or Pilot needs them). Sticky."""
    cur = read()
    if cur and cur.get("owner") == USER:
        cur["reason"] = reason[:160]
        _write(cur)
        return
    pilot_pid = int(cur.get("pid") or 0) if cur and cur.get("owner") == PILOT else None
    rec = {"owner": USER, "since": time.time(), "reason": reason[:160], "yielded_by": pilot_pid}
    if cur and cur.get("owner") == PILOT and cur.get("previous"):
        rec["previous"] = cur["previous"]
    _write(rec)


def hand_back() -> bool:
    """The person hands control back to the Pilot run they took it from."""
    cur = read()
    if not cur or cur.get("owner") != USER:
        return False
    yb = cur.get("yielded_by")
    if yb and _alive(yb):
        rec = {"owner": PILOT, "since": time.time(), "reason": "handed back", "pid": int(yb)}
        if cur.get("previous"):
            rec["previous"] = cur["previous"]
        _write(rec)
    else:
        _write(_valid(cur.get("previous")) if isinstance(cur.get("previous"), dict) else None)
    return True


def clear_if_pilot() -> None:
    """Stop: drop Pilot's (and the hand-over) record, leaving tools alone."""
    cur = read()
    if cur and cur.get("owner") in (PILOT, USER):
        _write(_valid(cur.get("previous")) if isinstance(cur.get("previous"), dict) else None)
