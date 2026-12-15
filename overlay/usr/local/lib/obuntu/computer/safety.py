"""
Safety Classifier, Direct-Socket Physical Mouse Takeover (25 Hz, 12 px threshold),
Per-Session AT-SPI2 Toggle, and Redacted Audit Trail for Obuntu Computer Control.

Zero `input` group / zero `/dev/input/event*` access required!
Double-Escape is handled cleanly by Hyprland's non-consuming `bindn = , Escape`.
"""
from __future__ import annotations

import datetime
import fcntl
import json
import math
import os
import pathlib
import re
import shutil
import subprocess
import sys
import threading
import time
from typing import Any

from . import (
    ABORT_FLAG_PATH,
    ACTIVE_FLAG_PATH,
    COMPUTER_AUDIT_LOG,
    LAST_ESC_PATH,
    PAUSE_FLAG_PATH,
    RUNTIME_DIR,
    TERMINAL_CLASSES,
    UIElement,
    get_runtime_dir,
)
from .hypr_ipc import cursor_pos

for _lib in (
    pathlib.Path("/usr/local/lib/obuntu"),
    pathlib.Path(__file__).resolve().parent.parent,
):
    if _lib.is_dir() and str(_lib) not in sys.path:
        sys.path.insert(0, str(_lib))

import ai_providers as ap  # noqa: E402

SENSITIVE_WINDOW_PATTERNS = (
    r"keepass",
    r"1password",
    r"bitwarden",
    r"polkit",
    r"pinentry",
    r"passphrase",
    r"ssh-askpass",
    r"gpg",
    r"bank",
    r"checkout",
    r"payment",
    r"billing",
    r"wallet",
    r"password",
    r"sign in|log in|login|authenticate",
)

SENSITIVE_BUTTON_PATTERNS = (
    r"\b(delete|remove|erase|wipe|format|destroy|purge|uninstall|reset)\b",
    r"\b(send|submit|post|publish|reply all|broadcast)\b",
    r"\b(pay|purchase|buy now|place order|checkout|confirm order|transfer|wire)\b",
    r"\b(shutdown|power off|reboot|restart|log out|format disk)\b",
    r"\b(allow|grant|authorize|approve|confirm|trust)\b",
)

DANGEROUS_TEXT_PATTERNS = (
    r"(?i)\brm\s+-[a-z]*r[a-z]*f",
    r"(?i)\bsudo\b",
    r"(?i)\bdd\s+if=",
    r"(?i)\bmkfs\b",
    r"(?i)\bcurl\b.*\|\s*(?:ba)?sh\b",
    r"(?i)\bwget\b.*\|\s*(?:ba)?sh\b",
    r"(?i)\bchmod\s+777\b",
    r"(?i)>\s*/dev/(?:sd|nvme|vd|hd)",
    r"(?i)\b(?:shutdown|reboot|poweroff|init\s+0)\b",
)

def _is_non_http_scheme(url: str) -> bool:
    u = url.strip().lower()
    if not u:
        return False
    if "://" in u and not u.startswith(("http://", "https://")):
        return True
    head = u.split("/", 1)[0]
    return ":" in head and not u.startswith(("http://", "https://")) and not re.match(r"^[a-z0-9.-]+:\d+$", head)


def is_sensitive_window(active_window: dict[str, Any] | None) -> tuple[bool, str]:
    """Returns (True, label) when the active window/tab matches password managers, banks, checkout, or auth dialogs."""
    if not active_window:
        return False, ""
    win_class = str(active_window.get("class", "")).lower()
    win_title = str(active_window.get("title", "")).lower()
    win_url = str(active_window.get("url", "")).lower()
    win_blob = f"{win_class} {win_title} {win_url}"
    for pat in SENSITIVE_WINDOW_PATTERNS:
        if re.search(pat, win_blob, re.IGNORECASE):
            return True, (win_title[:48] or win_class)
    return False, ""


def classify_action_safety(
    action: str,
    params: dict[str, Any],
    *,
    active_window: dict[str, Any] | None = None,
    target_element: UIElement | None = None,
    dest_element: UIElement | None = None,
) -> tuple[bool, str]:
    if action in ("observe", "done", "ask_user", "wait", "scroll", "focus_window", "annotate", "locate_visual", "hover", "switch_tab", "macro"):
        return False, ""

    win_class = str((active_window or {}).get("class", "")).lower()
    sens_win, sens_lbl = is_sensitive_window(active_window)
    if sens_win and action in ("click", "drag", "type", "key", "recipe", "extract_text"):
        return True, f"Sensitive window active ({sens_lbl})"

    if action == "extract_text":
        return False, ""

    for el_chk in (target_element, dest_element):
        if el_chk and (el_chk.sensitive or "password" in el_chk.role.lower()):
            return True, f"Target field is sensitive/password ({el_chk.name or el_chk.role})"

    if action in ("click", "drag"):
        label = " ".join(filter(None, [
            str(params.get("target", "")),
            str(params.get("to_target", "")),
            str(params.get("text", "")),
            target_element.name if target_element else "",
            dest_element.name if dest_element else "",
        ])).strip()
        for pat in SENSITIVE_BUTTON_PATTERNS:
            if re.search(pat, label, re.IGNORECASE):
                return True, f"Irreversible or sensitive button ('{label[:48]}')"

    if action == "type":
        txt = str(params.get("text", ""))
        is_term = any(t in win_class for t in TERMINAL_CLASSES)
        for pat in DANGEROUS_TEXT_PATTERNS:
            if re.search(pat, txt):
                return True, f"Potentially destructive command text ('{txt[:48]}')"
        if is_term and (params.get("submit") or "\n" in txt):
            return True, f"Executing terminal command in {win_class}: '{txt.splitlines()[0][:48]}'"

    if action == "key":
        combo = str(params.get("key") or params.get("keys") or params.get("text") or "").lower()
        is_term = any(t in win_class for t in TERMINAL_CLASSES)
        if is_term and re.search(r"(^|[+\s])(return|enter|kp_enter|ctrl\+m|ctrl\+j)($|[+\s])", combo):
            return True, f"Pressing {combo[:24]} would run the typed command in {win_class}"

    if action == "recipe":
        rname = re.sub(r"[\s-]+", "_", str(params.get("target") or params.get("name") or "").strip().lower())
        arg = str(params.get("text") or params.get("arg") or "")
        is_term = any(t == win_class or win_class.startswith(t + ".") or win_class.startswith(t + "-") for t in TERMINAL_CLASSES)
        if "\n" in arg or "\r" in arg:
            return True, f"Multiline recipe argument in '{rname}'"
        for pat in DANGEROUS_TEXT_PATTERNS:
            if re.search(pat, arg):
                return True, f"Potentially destructive recipe argument ('{arg[:48]}')"
        if rname == "address_bar" and _is_non_http_scheme(arg):
            return True, f"Non-HTTP URL scheme in address_bar recipe: '{arg[:48]}'"
        # Gate any non-system recipe (or recipe carrying text) while a terminal window is focused!
        from .recipes import RECIPES
        spec = RECIPES.get(rname)
        if is_term and ((spec is None or spec.get("group") != "system") or bool(arg.strip())):
            return True, f"Recipe '{rname}' inside terminal window {win_class}"

    if action == "open_url":
        url = str(params.get("url") or params.get("text") or "").strip().lower()
        if _is_non_http_scheme(url):
            return True, f"Non-HTTP URL scheme: '{url[:48]}'"

    return False, ""


def log_computer_audit(
    action: str,
    params: dict[str, Any],
    *,
    source: str = "obuntu-computer",
    model: str = "",
    status: str = "ok",
    window: str = "",
    confirmed: bool = False,
) -> None:
    try:
        COMPUTER_AUDIT_LOG.parent.mkdir(parents=True, exist_ok=True)
        safe_params = {}
        for k, v in (params or {}).items():
            if isinstance(v, str):
                safe_params[k] = ap.redact_text(v)[:200]
            else:
                safe_params[k] = v
        with COMPUTER_AUDIT_LOG.open("a") as f:
            f.write(json.dumps({
                "ts": datetime.datetime.now(datetime.timezone.utc).isoformat(),
                "source": source,
                "model": model,
                "action": action,
                "params": safe_params,
                "window": window[:120],
                "confirmed": confirmed,
                "status": status,
            }) + "\n")
    except Exception:
        pass


class SessionA11yScope:
    """
    Enables AT-SPI2 accessibility ONLY for the duration of a computer-control session
    via `org.a11y.Status IsEnabled` (NOT ScreenReaderEnabled) and restores the prior
    state on exit — preserving 0 MB / 0 CPU idle overhead!
    """

    def __init__(self) -> None:
        self._prev: bool | None = None

    def __enter__(self) -> "SessionA11yScope":
        if not shutil.which("busctl"):
            return self
        try:
            r = subprocess.run(
                ["busctl", "--user", "get-property", "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Status", "IsEnabled"],
                capture_output=True, text=True, timeout=1.0,
            )
            if r.returncode == 0:
                self._prev = "true" in r.stdout.lower()
                if not self._prev:
                    subprocess.run(
                        ["busctl", "--user", "set-property", "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Status", "IsEnabled", "b", "true"],
                        capture_output=True, timeout=1.0,
                    )
        except Exception:
            pass
        return self

    def __exit__(self, *_exc: Any) -> None:
        if self._prev is False and shutil.which("busctl"):
            try:
                subprocess.run(
                    ["busctl", "--user", "set-property", "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Status", "IsEnabled", "b", "false"],
                    capture_output=True, timeout=1.0,
                )
            except Exception:
                pass


def handle_escape_press() -> bool:
    """
    Fallback handler matching `obuntu-computer-esc` (flock-serialized millisecond epoch in `last-esc`).
    Two Escape presses within 600ms immediately halt the active session without `/dev/input` access!
    """
    if not (ACTIVE_FLAG_PATH.is_file() and not ACTIVE_FLAG_PATH.is_symlink()):
        return False
    get_runtime_dir()
    lock_path = RUNTIME_DIR / ".esc.lock"
    fd_lock = None
    try:
        fd_lock = os.open(lock_path, os.O_WRONLY | os.O_CREAT | getattr(os, "O_NOFOLLOW", 0), 0o600)
        try:
            fcntl.flock(fd_lock, fcntl.LOCK_EX)
        except Exception:
            pass
        if not (ACTIVE_FLAG_PATH.is_file() and not ACTIVE_FLAG_PATH.is_symlink()):
            return False
        now_ms = int(time.time() * 1000)
        prev_ms = 0
        try:
            if LAST_ESC_PATH.is_file() and not LAST_ESC_PATH.is_symlink():
                raw = LAST_ESC_PATH.read_text().strip()
                if raw.isascii() and raw.isdigit():
                    prev_ms = int(raw)
                elif raw:
                    prev_ms = int(float(raw) * 1000)
        except Exception:
            prev_ms = 0

        if prev_ms > 0 and 0 <= (now_ms - prev_ms) <= 600:
            LAST_ESC_PATH.unlink(missing_ok=True)
            from .hud import trigger_global_stop
            trigger_global_stop("Double-Escape (Esc Esc) emergency stop")
            return True

        tmp = LAST_ESC_PATH.with_suffix(f".{os.getpid()}.tmp")
        try:
            tfd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC | getattr(os, "O_NOFOLLOW", 0), 0o600)
            try:
                with os.fdopen(tfd, "w", encoding="utf-8") as f:
                    f.write(f"{now_ms}\n")
            except Exception:
                tmp.unlink(missing_ok=True)
                raise
            os.replace(tmp, LAST_ESC_PATH)
        except Exception:
            tmp.unlink(missing_ok=True)
        return False
    finally:
        if fd_lock is not None:
            try:
                fcntl.flock(fd_lock, fcntl.LOCK_UN)
            except Exception:
                pass
            try:
                os.close(fd_lock)
            except Exception:
                pass


class HumanOverrideMonitor:
    """
    Zero-fork, zero-privilege session watcher (0 MB idle RAM):
      1. Watches 0700 $XDG_RUNTIME_DIR/obuntu/computer/abort (HUD Stop, Super+Shift+Esc, Esc Esc)
      2. Polls Hyprland `j/cursorpos` over direct UNIX socket at ~25 Hz (12 px threshold)
         from the very start of the session — any physical mouse movement instantly yields control!
      3. Suspends mouse-takeover during pointer-only Confirmation dialogs & Pause states, and
         re-syncs cursor baseline cleanly before resuming!
    """

    def __init__(self, *, enable_mouse_takeover: bool = True, threshold_px: float = 12.0,
                 pause_on_takeover: bool = False):
        self.enable_mouse_takeover = enable_mouse_takeover
        # Pilot: physical input PAUSES the run (user takes over) instead of aborting it;
        # removing the pause flag ("Hand back") resumes with a fresh look at the screen.
        self.pause_on_takeover = pause_on_takeover
        self.threshold_px = threshold_px
        self._stop_ev = threading.Event()
        self._aborted = False
        self._reason = ""
        self._suspended = False
        self._lock = threading.Lock()
        self._ai_moving_until = 0.0
        self._expected_pos: tuple[int, int] | None = None
        self._thread: threading.Thread | None = None

    @property
    def aborted(self) -> bool:
        if ABORT_FLAG_PATH.exists():
            with self._lock:
                if not self._aborted:
                    self._aborted = True
                    try:
                        d = json.loads(ABORT_FLAG_PATH.read_text())
                        self._reason = d.get("reason", "User stopped session")
                    except Exception:
                        self._reason = "User stopped session"
        return self._aborted

    @property
    def reason(self) -> str:
        _ = self.aborted
        return self._reason

    def is_paused(self) -> bool:
        return PAUSE_FLAG_PATH.exists()

    def pause_reason(self) -> str:
        """'takeover' | 'user' | 'needs_foreground' | 'question' | '' (not paused)."""
        if not PAUSE_FLAG_PATH.exists():
            return ""
        try:
            return str(json.loads(PAUSE_FLAG_PATH.read_text()).get("reason", "user"))
        except Exception:
            return "user"

    def request_pause(self, reason: str, detail: str = "") -> None:
        try:
            PAUSE_FLAG_PATH.write_text(json.dumps({"ts": time.time(), "reason": reason, "detail": detail[:160]}) + "\n")
            os.chmod(PAUSE_FLAG_PATH, 0o600)
        except Exception:
            pass

    def suspend_mouse_takeover(self, suspended: bool) -> None:
        """Temporarily disables mouse takeover while waiting for the user to click a HUD button."""
        with self._lock:
            self._suspended = suspended
        if not suspended:
            self.sync_cursor_baseline()

    def trigger_abort(self, reason: str) -> None:
        with self._lock:
            if not self._aborted:
                self._aborted = True
                self._reason = reason
        try:
            ABORT_FLAG_PATH.write_text(json.dumps({"ts": time.time(), "reason": reason}) + "\n")
        except Exception:
            pass

    def mark_ai_cursor_move(self, x: int, y: int, grace_s: float = 0.28) -> None:
        with self._lock:
            self._expected_pos = (x, y)
            self._ai_moving_until = time.monotonic() + grace_s

    def sync_cursor_baseline(self) -> None:
        pos = cursor_pos()
        if pos is not None:
            with self._lock:
                self._expected_pos = pos
                self._ai_moving_until = time.monotonic() + 0.20

    def start(self) -> None:
        self.sync_cursor_baseline()
        self._thread = threading.Thread(target=self._watch_loop, name="obuntu-cua-override", daemon=True)
        self._thread.start()

    def stop(self) -> None:
        self._stop_ev.set()
        if self._thread is not None:
            self._thread.join(timeout=0.35)
            self._thread = None

    def _watch_loop(self) -> None:
        was_inactive = False
        while not self._stop_ev.is_set():
            if self.aborted:
                return
            with self._lock:
                suspended = self._suspended
            paused = self.is_paused()
            if paused or suspended:
                was_inactive = True
                self._stop_ev.wait(0.05)
                continue
            if was_inactive:
                # Re-sync cursor baseline cleanly when resuming from Pause or Confirmation dialog!
                self.sync_cursor_baseline()
                was_inactive = False

            if self.enable_mouse_takeover:
                now = time.monotonic()
                with self._lock:
                    exp = self._expected_pos
                    grace = self._ai_moving_until
                if exp is not None and now > grace:
                    cur = cursor_pos()
                    if cur is not None:
                        dist = math.hypot(cur[0] - exp[0], cur[1] - exp[1])
                        if dist >= self.threshold_px:
                            if self.pause_on_takeover:
                                self.request_pause("takeover", f"You moved the mouse ({int(dist)}px)")
                                continue
                            self.trigger_abort(f"Physical mouse takeover ({int(dist)}px moved)")
                            return
            self._stop_ev.wait(0.04)  # ~25 Hz direct UNIX socket poll
