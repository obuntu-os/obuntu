"""
Live On-Screen HUD Controller for Obuntu Computer Control.
Uses strict 0700 $XDG_RUNTIME_DIR/obuntu/computer/ with cryptographic 128-bit nonces.
Supports transparent capture-hiding (so HUD overlays never pollute OCR or SoM captures)
and fail-closed confirmation gates (never defaults Enter to Approve!).
"""
from __future__ import annotations

import atexit
import fcntl
import json
import os
import pathlib
import secrets
import shutil
import subprocess
import threading
import time
from typing import Any

from . import (
    ABORT_FLAG_PATH,
    ACTIVE_FLAG_PATH,
    CONFIRM_REQ_PATH,
    CONFIRM_RESP_PATH,
    HUD_STATE_PATH,
    PAUSE_FLAG_PATH,
    Rect,
    get_runtime_dir,
)


def _atomic_write(path: pathlib.Path, data: dict[str, Any]) -> None:
    get_runtime_dir()
    tmp = path.with_suffix(path.suffix + f".{os.getpid()}.{threading.get_ident()}.tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0), 0o600)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as f:
            f.write(json.dumps(data, separators=(",", ":")))
    except Exception:
        tmp.unlink(missing_ok=True)
        raise
    os.replace(tmp, path)


CONFIRM_STALE_S = 300.0


def _pid_alive(pid: Any) -> bool:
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


def card_is_live(card: dict[str, Any] | None, now: float | None = None) -> bool:
    """A card on screen must be answerable: its requester still waits and its time is not up.
    (Cards from older code have no pid/deadline: they count as stale.)"""
    if not isinstance(card, dict) or not card.get("nonce"):
        return False
    t = time.time() if now is None else now
    try:
        if float(card.get("deadline") or 0) < t:
            return False
    except (TypeError, ValueError):
        return False
    return _pid_alive(card.get("pid"))


def clear_stale_confirm() -> bool:
    """Remove an approval card whose requester died or whose time ran out (obuntu-computer runs
    this; the overlay also hides such cards on its own). True when something was removed."""
    removed = False
    try:
        req = json.loads(CONFIRM_REQ_PATH.read_text()) if CONFIRM_REQ_PATH.is_file() else None
    except (OSError, ValueError):
        req = {}
    if req is not None and not card_is_live(req):
        CONFIRM_REQ_PATH.unlink(missing_ok=True)
        CONFIRM_RESP_PATH.unlink(missing_ok=True)
        removed = True
    try:
        st = json.loads(HUD_STATE_PATH.read_text()) if HUD_STATE_PATH.is_file() else None
    except (OSError, ValueError):
        st = None
    if isinstance(st, dict) and st.get("confirm") and not card_is_live(st["confirm"]):
        st["confirm"] = None
        if st.get("status") == "confirm":
            owner_alive = _pid_alive(st.get("pid")) if st.get("pid") else False
            st["status"] = "active" if owner_alive else "idle"
            st["active"] = owner_alive
            if not owner_alive:
                ACTIVE_FLAG_PATH.unlink(missing_ok=True)
        st["ts"] = time.time()
        try:
            _atomic_write(HUD_STATE_PATH, st)
            removed = True
        except Exception:
            pass
    return removed


def _pending_confirm() -> dict[str, Any] | None:
    """The approval card that is up right now (any session's), so a hud.json write from another
    Pilot/MCP session never hides it."""
    try:
        if CONFIRM_REQ_PATH.is_symlink() or not CONFIRM_REQ_PATH.is_file():
            return None
        if time.time() - CONFIRM_REQ_PATH.stat().st_mtime > CONFIRM_STALE_S:
            return None
        d = json.loads(CONFIRM_REQ_PATH.read_text())
        return d if card_is_live(d) else None
    except (OSError, ValueError):
        return None


class _ConfirmTurn:
    """One approval card on screen at a time across every Pilot/MCP process: an exclusive flock on
    confirm.lock. The next request waits its turn (Stop still aborts) instead of overwriting the
    card, so each waiter only ever sees the answer to its own nonce."""

    def __init__(self, wait_s: float) -> None:
        self.wait_s = wait_s
        self.fd: int | None = None

    def acquire(self) -> str:
        get_runtime_dir()
        path = CONFIRM_REQ_PATH.with_name("confirm.lock")
        self.fd = os.open(path, os.O_RDWR | os.O_CREAT | getattr(os, "O_NOFOLLOW", 0), 0o600)
        deadline = time.monotonic() + self.wait_s
        while True:
            try:
                fcntl.flock(self.fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
                return "ok"
            except BlockingIOError:
                pass
            if ABORT_FLAG_PATH.exists():
                return "abort"
            if time.monotonic() >= deadline:
                return "timeout"
            time.sleep(0.05)

    def release(self) -> None:
        if self.fd is not None:
            try:
                fcntl.flock(self.fd, fcntl.LOCK_UN)
            finally:
                os.close(self.fd)
                self.fd = None


def _quickshell_running() -> bool:
    if not os.environ.get("WAYLAND_DISPLAY"):
        return False
    try:
        for p in pathlib.Path("/proc").iterdir():
            if not p.name.isdigit():
                continue
            try:
                if (p / "comm").read_text().strip() == "quickshell":
                    return True
            except Exception:
                pass
    except Exception:
        pass
    return False


HUD_STALE_S = 60.0          # a non-Pilot owner that has not updated the HUD for this long is gone


def _read_hud() -> dict[str, Any] | None:
    try:
        d = json.loads(HUD_STATE_PATH.read_text())
        return d if isinstance(d, dict) else None
    except (OSError, ValueError):
        return None


def hud_is_stale(st: dict[str, Any] | None, now: float | None = None) -> bool:
    """An active HUD whose owner is gone: no pid, a dead pid, or (for agents other than Pilot,
    which can think for a long time between updates) no update for HUD_STALE_S."""
    if not st or not st.get("active"):
        return False
    if not _pid_alive(st.get("pid")):
        return True
    t = time.time() if now is None else now
    return st.get("owner", "pilot") != "pilot" and t - float(st.get("ts") or 0) > HUD_STALE_S


def _idle_state(confirm: dict[str, Any] | None = None) -> dict[str, Any]:
    return {"ts": time.time(), "active": False, "status": "idle", "capturing": False, "model": "", "caption": "",
            "step": 0, "max_steps": 0, "target": None, "target_label": "", "ripple": None, "confirm": confirm,
            "pid": None, "owner": None, "mouse_free": False}


def sync_external_pause(paused: bool, reason: str = "user") -> bool:
    """Reflect explicit HUD Pause / Resume immediately for non-Pilot (MCP) HUD owners."""
    st = _read_hud()
    if not st or not st.get("active") or st.get("owner", "pilot") == "pilot":
        return False
    if not _pid_alive(st.get("pid")):
        return False
    if st.get("confirm"):
        return False
    if paused:
        st["status"] = "paused"
        st["paused_reason"] = reason or "user"
        st["control"] = "user"
        st["caption"] = "Paused — click Resume when ready"
    else:
        if st.get("status") != "paused":
            return False
        st["status"] = "active"
        st["paused_reason"] = ""
        st["control"] = st.get("owner") or "mcp"
        st["caption"] = "Resumed"
    st["ts"] = time.time()
    try:
        _atomic_write(HUD_STATE_PATH, st)
        return True
    except Exception:
        return False


def clear_stale_hud() -> bool:
    """obuntu-computer runs this: an 'in control' pill left by a process that is gone goes idle."""
    st = _read_hud()
    if not hud_is_stale(st):
        return False
    try:
        _atomic_write(HUD_STATE_PATH, _idle_state(_pending_confirm()))
    except Exception:
        return False
    ACTIVE_FLAG_PATH.unlink(missing_ok=True)
    return True


class HudController:
    def __init__(self, model_label: str = "local", mode: str = "active", *, owner: str = "pilot",
                 owner_label: str = "", idle_after_s: float | None = None,
                 on_idle: Any = None, mouse_free: bool = False):
        self.model_label = model_label
        self.mode = mode  # active | guide
        # Who the pill names: "pilot" (Obuntu's Pilot) or an outside agent ("mcp": "An AI agent").
        self.owner = owner
        self.owner_label = owner_label or ("Pilot" if owner == "pilot" else "An AI agent")
        # Agents without a task loop (MCP): the HUD goes idle this long after their last action.
        self.idle_after_s = idle_after_s
        self.on_idle = on_idle
        # True when running in Co-Pilot mode (casual mouse movement does not pause the agent).
        self.mouse_free = bool(mouse_free)
        self._seq = 0
        self._idle_timer: threading.Timer | None = None
        self._atexit = False
        self.active = False
        self._last_state: dict[str, Any] = {}
        self._lock = threading.Lock()
        # Pilot panel extras merged into every hud.json write: task_id, backend{id,label,privacy},
        # paused_reason, thumb, mode. Set by the Pilot loops; harmless for older readers.
        self.extra: dict[str, Any] = {}
        self._my_nonce = ""

    def update(
        self,
        *,
        status: str = "active",  # idle | active | guide | paused | confirm | done | aborted
        caption: str = "",
        step: int = 0,
        max_steps: int = 0,
        target_rect: Rect | dict[str, int] | None = None,
        target_label: str = "",
        ripple: tuple[int, int] | None = None,
        capturing: bool = False,
        confirm: dict[str, Any] | None = None,
        model_label: str | None = None,
        mouse_free: bool | None = None,
    ) -> None:
        if model_label:
            self.model_label = model_label
        if mouse_free is not None:
            self.mouse_free = bool(mouse_free)
        self.active = status in ("active", "guide", "paused", "confirm")
        if self.active and not self._atexit:
            atexit.register(self._exit_clear)     # the pill never outlives this process
            self._atexit = True
        self._seq += 1
        if self.active and self.idle_after_s:
            self._arm_idle(self._seq)
        if self.active:
            try:
                get_runtime_dir()
                ACTIVE_FLAG_PATH.write_text(str(os.getpid()))
            except Exception:
                pass
        else:
            ACTIVE_FLAG_PATH.unlink(missing_ok=True)

        if confirm is None:
            pend = _pending_confirm()
            if pend is not None:          # another session's card is up: keep showing it
                confirm, status = pend, "confirm"
        rect_dict = None
        if isinstance(target_rect, Rect):
            rect_dict = target_rect.to_dict()
        elif isinstance(target_rect, dict):
            rect_dict = target_rect

        state = {
            "ts": time.time(),
            "active": self.active,
            "status": status,
            "capturing": capturing,
            "model": self.model_label,
            "caption": caption[:160],
            "step": step,
            "max_steps": max_steps,
            "target": rect_dict,
            "target_label": target_label[:80],
            "ripple": {"x": ripple[0], "y": ripple[1], "ts": time.time()} if ripple else None,
            "confirm": confirm,
            "pid": os.getpid(),
            "owner": self.owner,
            "owner_label": self.owner_label,
            "mouse_free": self.mouse_free,
            **self.extra,
        }
        with self._lock:
            self._last_state = state
            try:
                _atomic_write(HUD_STATE_PATH, state)
            except Exception:
                pass

    def hide_for_capture(self, hide: bool) -> None:
        """Briefly hides the HUD layer during grim capture so HUD boxes/text never leak into OCR/SoM."""
        with self._lock:
            if not self._last_state or not _quickshell_running():
                return
            st = dict(self._last_state)
            st["capturing"] = hide
            st["ts"] = time.time()
            try:
                _atomic_write(HUD_STATE_PATH, st)
            except Exception:
                return
        if hide:
            time.sleep(0.05)

    def flash_and_clear(self, status: str, caption: str, hold_s: float = 1.4) -> None:
        self.update(status=status, caption=caption)
        if _quickshell_running() and hold_s > 0:
            time.sleep(min(hold_s, 3.0))
        self.clear()

    def _arm_idle(self, seq: int) -> None:
        if self._idle_timer is not None:
            self._idle_timer.cancel()
        t = threading.Timer(float(self.idle_after_s or 0), self._idle_fire, args=(seq,))
        t.daemon = True
        self._idle_timer = t
        t.start()

    def _idle_fire(self, seq: int) -> None:
        if seq != self._seq or not self.active:
            return                                   # something happened since: not idle
        if PAUSE_FLAG_PATH.exists():
            return                                   # keep the paused banner visible until Resume / Stop
        self.clear()
        if self.on_idle is not None:
            try:
                self.on_idle()
            except Exception:
                pass

    def _exit_clear(self) -> None:
        cur = _read_hud()
        if cur and cur.get("active") and cur.get("pid") == os.getpid():
            self.clear()

    def clear(self, force: bool = False) -> None:
        self.active = False
        self._seq += 1
        if self._idle_timer is not None:
            self._idle_timer.cancel()
            self._idle_timer = None
        cur = _read_hud()
        others = not force and bool(cur and cur.get("active") and cur.get("pid") not in (None, os.getpid())
                      and _pid_alive(cur.get("pid")))
        if not others:                               # never blank another live session's pill
            ACTIVE_FLAG_PATH.unlink(missing_ok=True)
        with self._lock:
            try:
                if not others:
                    _atomic_write(HUD_STATE_PATH, _idle_state(_pending_confirm()))
            except Exception:
                pass
        pend = _pending_confirm()
        if pend is None or pend.get("nonce") == self._my_nonce:   # never another session's card
            CONFIRM_REQ_PATH.unlink(missing_ok=True)
            CONFIRM_RESP_PATH.unlink(missing_ok=True)

    def request_confirmation(self, summary: str, reason: str, target_rect: Rect | None = None, timeout_s: float = 40.0,
                             extra: dict | None = None, detail_out: dict | None = None) -> str:
        """
        extra: more card fields (an access card: kind/client/scopes, see computer/grants.py).
        detail_out: filled with the person's whole answer (scopes ticked, remember choice).
        Fail-closed human confirmation gate using a 128-bit cryptographic nonce:
          1. Native Quickshell ComputerOverlay card (pointer-only Approve, Esc=Abort)
          2. Fuzzel dmenu fallback with 'Deny Action' as FIRST/default item (never Approve first!)
          3. Interactive TTY prompt (default Deny)
          4. Non-interactive -> Deny (fail-closed)
        Returns: 'approve' | 'deny' | 'abort'
        """
        nonce = secrets.token_hex(16)

        if (extra or {}).get("kind") == "secret" and not _quickshell_running():
            return "deny"          # a private password needs the masked card; fuzzel / a terminal cannot hide it from the agent

        if _quickshell_running():
            turn = _ConfirmTurn(wait_s=max(timeout_s * 3, 60.0))
            got = turn.acquire()
            if got != "ok":
                turn.release()
                return "abort" if got == "abort" else "deny"
            self._my_nonce = nonce
            CONFIRM_RESP_PATH.unlink(missing_ok=True)
            confirm_obj = {
                "nonce": nonce,
                "summary": summary[:160],
                "reason": reason[:160],
                "pid": os.getpid(),                       # the overlay hides the card if this dies
                "deadline": round(time.time() + timeout_s, 3),
                **(extra or {}),
            }
            try:
                _atomic_write(CONFIRM_REQ_PATH, confirm_obj)
            except Exception:
                pass
            self.update(
                status="confirm",
                caption=f"Confirmation required: {summary}",
                target_rect=target_rect,
                target_label="Confirm Action",
                confirm=confirm_obj,
            )
            try:
                deadline = time.monotonic() + timeout_s
                while time.monotonic() < deadline:
                    if ABORT_FLAG_PATH.exists():
                        return "abort"
                    if CONFIRM_RESP_PATH.is_file():
                        try:
                            resp = json.loads(CONFIRM_RESP_PATH.read_text())
                            if resp.get("nonce") == nonce:
                                if detail_out is not None:
                                    detail_out.update(resp)
                                dec = str(resp.get("decision", "deny")).lower()
                                return dec if dec in ("approve", "deny", "abort") else "deny"
                        except Exception:
                            pass
                    time.sleep(0.08)
                return "deny"
            finally:
                CONFIRM_RESP_PATH.unlink(missing_ok=True)
                CONFIRM_REQ_PATH.unlink(missing_ok=True)
                self._my_nonce = ""
                try:
                    cur = _read_hud()
                    if cur and isinstance(cur.get("confirm"), dict) and cur["confirm"].get("nonce") == nonce:
                        self.update(status="active", caption="", confirm=None)
                except Exception:
                    pass
                turn.release()

        access = (extra or {}).get("kind") == "access"
        offered = [x["id"] for x in (extra or {}).get("scopes", [])]
        if access and os.environ.get("WAYLAND_DISPLAY") and shutil.which("fuzzel"):
            who = (extra or {}).get("client", "this app")
            opts = ["Deny", "Allow once (this session)"] + ([f"Always allow {who}"] if extra.get("can_remember") else [])
            r = subprocess.run(["fuzzel", "--dmenu", f"--prompt={who}: {', '.join(offered)}"[:90], "--width=60", "--lines=3"],
                               input="\n".join(opts) + "\n", text=True, capture_output=True)
            ch = r.stdout.strip().lower()
            if detail_out is not None:
                detail_out.update({"scopes": offered, "remember": "always" if ch.startswith("always") else "once"})
            return "approve" if ch.startswith(("allow", "always")) else "deny"

        if os.environ.get("WAYLAND_DISPLAY") and shutil.which("fuzzel"):
            # Fail-closed: Deny is FIRST so a stray/injected Return never approves!
            prompt_opts = "Deny Action\nTake Over / Abort\nApprove Once\n"
            r = subprocess.run(
                ["fuzzel", "--dmenu", f"--prompt=Confirm ({reason[:32]}) ❯ ", "--width=54", "--lines=3"],
                input=prompt_opts, text=True, capture_output=True,
            )
            ch = r.stdout.strip().lower()
            if ch == "approve once":
                return "approve"
            if "abort" in ch or "take over" in ch:
                return "abort"
            return "deny"

        if access and os.isatty(0):
            print(f"\n[ACCESS] {(extra or {}).get('client', 'An app')} asks to: {', '.join(offered)}")
            try:
                ans = input("  [o]nce this session / [a]lways / [d]eny? [d]: ").strip().lower()
            except EOFError:
                return "deny"
            if detail_out is not None:
                detail_out.update({"scopes": offered, "remember": "always" if ans.startswith("a") else "once"})
            return "approve" if ans[:1] in ("o", "a", "y") else "deny"

        if os.isatty(0):
            print(f"\n[SAFETY GATE] {reason}")
            print(f"  Action: {summary}")
            try:
                ans = input("  [a]pprove once / [d]eny / [q]uit & take over? [d]: ").strip().lower()
            except EOFError:
                return "deny"
            if ans in ("a", "y", "yes", "approve"):
                return "approve"
            if ans in ("q", "abort", "stop"):
                return "abort"
            return "deny"

        return "deny"


def trigger_global_stop(reason: str = "User stopped session") -> None:
    try:
        get_runtime_dir()
        ABORT_FLAG_PATH.write_text(json.dumps({"ts": time.time(), "reason": reason}) + "\n")
    except Exception:
        pass
    PAUSE_FLAG_PATH.unlink(missing_ok=True)
    ACTIVE_FLAG_PATH.unlink(missing_ok=True)
    HudController().clear(force=True)


def clear_control_flags() -> None:
    get_runtime_dir()
    ABORT_FLAG_PATH.unlink(missing_ok=True)
    PAUSE_FLAG_PATH.unlink(missing_ok=True)
    CONFIRM_REQ_PATH.unlink(missing_ok=True)
    CONFIRM_RESP_PATH.unlink(missing_ok=True)
