"""Is the screen locked? One answer for the shell (obuntu-lockwatch) and everything that acts on the desktop.

Core module (not under computer/, so the shell works without the AI package).

hyprlock (ext-session-lock) hides every other surface, so an AI agent can neither see nor use the
screen while it is up: anything it typed would land in the password box, anything it clicked would be
lost. While locked, computer control pauses: actions are refused with "paused: screen locked", the
Pilot waits (HUD: "Paused: screen locked") and carries on a moment after the owner unlocks.

Detection is the lock program's own process (hyprlock; swaylock / gtklock too), looked up in /proc, so it
holds however the lock was started (idle, lid, Super+L, the Lock button, `loginctl lock-session`).
Under OBUNTU_TESTING=1 only a marker file ($XDG_RUNTIME_DIR/obuntu/computer/fake-locked) counts, so a test never reads the
machine it runs on.

Idle-lock deferral (optional, off by default): `defer_idle_lock()` decides whether hypridle's lock
timeout should wait because an AI agent is actively working. See obuntu-idle-lock.
"""
from __future__ import annotations

import json
import os
import pathlib
import sys
import time
from typing import Callable


LOCKERS = ("hyprlock", "swaylock", "gtklock")
PAUSED_TEXT = "Paused: screen locked"
REFUSAL = ("paused: screen locked. The owner's screen is locked, so computer control is paused and nothing was done "
           "(never type into the lock screen). It resumes by itself once the owner unlocks; do not retry in a loop. "
           "Wait, or tell the owner you are paused.")
SETTLE_S = 3.0                       # after unlock: the pill says "Paused: screen locked" this long, then work resumes

def _runtime_dir() -> pathlib.Path:
    """$XDG_RUNTIME_DIR/obuntu/computer, the same directory computer/__init__.py uses (read each time: tests move it)."""
    comp = sys.modules.get("computer")            # already imported: the very same directory it uses
    if comp is not None and getattr(comp, "RUNTIME_DIR", None):
        return pathlib.Path(comp.RUNTIME_DIR)
    base = os.environ.get("XDG_RUNTIME_DIR", "").strip() or f"/run/user/{os.getuid()}"
    return pathlib.Path(base) / "obuntu" / "computer"


class _Fake:
    """FAKE_PATH stays a plain path-like for tests, following XDG_RUNTIME_DIR."""
    def __getattr__(self, n):
        return getattr(_runtime_dir() / "fake-locked", n)

    def __fspath__(self):
        return str(_runtime_dir() / "fake-locked")


FAKE_PATH = _Fake()
_UID = os.getuid()
_cache: tuple[float, bool] = (0.0, False)


def _testing() -> bool:
    return os.environ.get("OBUNTU_TESTING") == "1"


def _scan() -> bool:
    if _testing():
        return FAKE_PATH.exists()
    try:
        names = os.listdir("/proc")
    except OSError:
        return False
    for n in names:
        if not n.isdigit():
            continue
        try:
            with open(f"/proc/{n}/comm", "rb") as f:
                comm = f.read(32).strip().decode("ascii", "replace")
            if comm in LOCKERS and os.stat(f"/proc/{n}").st_uid == _UID:
                return True
        except OSError:
            continue
    return False


class Watcher:
    """Cheap repeated lookups for a long-lived process: only pids that appeared since the last look are read."""

    def __init__(self) -> None:
        self.comm: dict[str, str] = {}

    def locked(self) -> bool:
        if _testing():
            return FAKE_PATH.exists()
        try:
            names = [n for n in os.listdir("/proc") if n.isdigit()]
        except OSError:
            return False
        alive = set(names)
        for gone in [n for n in self.comm if n not in alive]:
            del self.comm[gone]
        found = False
        for n in names:
            c = self.comm.get(n)
            if c is None:
                try:
                    with open(f"/proc/{n}/comm", "rb") as f:
                        c = f.read(32).strip().decode("ascii", "replace")
                    if c in LOCKERS and os.stat(f"/proc/{n}").st_uid != _UID:
                        c = "other-user"
                except OSError:
                    continue
                self.comm[n] = c
            if c in LOCKERS:
                found = True
        return found


def watch(poll_s: float = 0.3, sleep: Callable[[float], None] = time.sleep):
    """Yields True / False once at the start and then on every change (obuntu-lockwatch feeds the shell with it)."""
    w, last = Watcher(), None
    while True:
        now = w.locked()
        if now != last:
            last = now
            yield now
        sleep(poll_s)


def is_locked(max_age_s: float = 0.2) -> bool:
    """True while the lock screen is up. Cached for max_age_s so a burst of actions costs one scan."""
    global _cache
    now = time.monotonic()
    if max_age_s > 0 and now - _cache[0] < max_age_s:
        return _cache[1]
    _cache = (now, _scan())
    return _cache[1]


def forget() -> None:
    global _cache
    _cache = (0.0, False)


def refusal() -> str:
    return REFUSAL


def wait_while_locked(on_locked: Callable[[], None] | None = None, on_settle: Callable[[], None] | None = None,
                      should_stop: Callable[[], bool] | None = None, sleep: Callable[[float], None] = time.sleep,
                      settle_s: float = SETTLE_S) -> bool:
    """Blocks while the screen is locked, then waits settle_s more so the owner sees the pill and can stop.
    Returns True when it had to wait at all. A stop request ends the wait early."""
    if not is_locked(0):
        return False
    if on_locked:
        on_locked()
    while is_locked(0) and not (should_stop and should_stop()):
        sleep(0.25)
    if on_settle:
        on_settle()
    t = 0.0
    while t < settle_s and not (should_stop and should_stop()):
        sleep(0.25)
        t += 0.25
    return True


# ---- optional: "Don't lock while an AI agent is actively working" ----------------------------------

MAX_DEFER_MIN = 30
SETTINGS_PATH = pathlib.Path(os.environ.get("XDG_CONFIG_HOME") or (pathlib.Path.home() / ".config")) / "obuntu" / "lock-settings.json"


def read_settings() -> dict:
    try:
        d = json.loads(SETTINGS_PATH.read_text())
        return d if isinstance(d, dict) else {}
    except (OSError, ValueError):
        return {}


def defer_enabled() -> bool:
    return bool(read_settings().get("ai_keeps_unlocked", False))


def set_defer(on: bool) -> None:
    d = read_settings()
    d["ai_keeps_unlocked"] = bool(on)
    SETTINGS_PATH.parent.mkdir(parents=True, exist_ok=True)
    tmp = SETTINGS_PATH.with_suffix(".tmp")
    tmp.write_text(json.dumps(d) + "\n")
    os.replace(tmp, SETTINGS_PATH)


def ai_working(now: float | None = None, fresh_s: float = 180.0) -> bool:
    """An agent (Pilot or an MCP client) acted on the desktop recently: its HUD is live and fresh."""
    now = time.time() if now is None else now
    try:
        st = json.loads((_runtime_dir() / "hud.json").read_text())
    except (OSError, ValueError):
        return False
    if not isinstance(st, dict) or st.get("status") not in ("active", "confirm"):
        return False
    try:
        return now - float(st.get("ts") or st.get("updated") or 0) <= fresh_s
    except (TypeError, ValueError):
        return False


def owner_away(lid_closed: bool | None = None, presence_away: bool | None = None) -> bool:
    """The owner is away: the lid is shut (or a presence sensor says they left). Never defer the lock then."""
    if lid_closed is None:
        lid_closed = False
        try:
            for p in pathlib.Path("/proc/acpi/button/lid").glob("*/state"):
                if "closed" in p.read_text():
                    lid_closed = True
        except OSError:
            pass
    return bool(lid_closed or presence_away)


def defer_idle_lock(since: float | None, now: float | None = None, *, managed: bool = False,
                    lid_closed: bool | None = None, working: bool | None = None) -> tuple[bool, str]:
    """(defer?, why). `since`: when the first deferral began (None = now). Policy-managed locks are never deferred."""
    now = time.time() if now is None else now
    if managed:
        return False, "the lock timeout is set by your organisation"
    if not defer_enabled():
        return False, "setting is off"
    if owner_away(lid_closed):
        return False, "the owner is away (lid closed)"
    if not (ai_working() if working is None else working):
        return False, "no AI agent is working"
    if since is not None and now - since >= MAX_DEFER_MIN * 60:
        return False, f"already held off for {MAX_DEFER_MIN} minutes"
    return True, "an AI agent is working"
