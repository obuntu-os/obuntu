"""
Safety Classifier, Direct-Socket Physical Mouse Takeover (25 Hz, deliberate >= 180 px moves),
Per-Session AT-SPI2 Toggle, and Redacted Audit Trail for Obuntu Computer Control.

Zero `input` group / zero `/dev/input/event*` access required!
Double-Escape is handled cleanly by Hyprland's non-consuming `bindn = , Escape`.
"""
from __future__ import annotations

import contextlib
import datetime
import fcntl
import json
import math
import os
import re
import shutil
import subprocess
import threading
import time
from typing import Any

from . import (
    ABORT_FLAG_PATH,
    ACTIVE_FLAG_PATH,
    CONFIRM_REQ_PATH,
    AGENT_TYPING_PATH,
    COMPUTER_AUDIT_LOG,
    LAST_ESC_PATH,
    PAUSE_FLAG_PATH,
    RUNTIME_DIR,
    TERMINAL_CLASSES,
    UIElement,
    get_runtime_dir,
)
from .hypr_ipc import cursor_pos

from ai import providers as ap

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


# Situations Pilot must hand to the user instead of acting or flailing: it never types
# passwords, solves CAPTCHAs or answers system authentication prompts itself.
HANDOFF_PROMPT_WINDOWS = re.compile(
    r"polkit|pinentry|ssh-askpass|gcr-prompter|seahorse|passphrase|authentication required|"
    r"authenticate|unlock (login )?keyring|enter password|password required|sudo password", re.I)
HANDOFF_CAPTCHA = re.compile(r"captcha|recaptcha|hcaptcha|turnstile|verify (that )?you('| a)re (a )?human|i'?m not a robot|are you a robot", re.I)
HANDOFF_2FA = re.compile(r"verification code|two[- ]factor|2-step|2fa|one[- ]time (pass)?code|authenticator app|security key", re.I)


def detect_handoff(
    active_window: dict[str, Any] | None,
    elements: list[UIElement] | None = None,
    windows: list[dict[str, Any]] | None = None,
) -> tuple[str, str] | None:
    """Returns (kind, plain reason) when something on screen needs the person, else None.

    kind: password_prompt | captcha | two_factor | sign_in"""
    aw = active_window or {}
    for w in [aw] + [w for w in (windows or []) if w is not aw]:
        blob = f"{w.get('class', '')} {w.get('title', '')}"
        if HANDOFF_PROMPT_WINDOWS.search(blob):
            title = str(w.get("title") or w.get("class") or "").strip()[:60]
            return "password_prompt", f"A password prompt is open{f' ({title})' if title else ''}. Pilot never types passwords."
    names = " | ".join(f"{e.name} {e.value}" for e in (elements or [])[:120] if e.name or e.value)
    page = f"{aw.get('title', '')} {aw.get('url', '')} {names}"
    if HANDOFF_CAPTCHA.search(page):
        return "captcha", "This page wants to check you're human (a CAPTCHA)."
    pw_fields = [e for e in (elements or []) if (e.sensitive and e.editable) or "password" in e.role.lower()]
    if HANDOFF_2FA.search(page) and any(e.editable for e in (elements or [])):
        return "two_factor", "It's asking for a verification code."
    if pw_fields:
        where = str(aw.get("title") or aw.get("class") or "this window").strip()[:60]
        return "sign_in", f"{where} wants you to sign in. Pilot never types passwords."
    return None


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

    if action == "set":
        # OS settings through the Obuntu Agent API: its own safety class decides (Wi-Fi off, VPN,
        # touchpad off, screen scale... need the person's OK). Unknown ids are gated too.
        cap_id = str(params.get("target") or params.get("capability") or "")
        try:
            from system.agent_api import CONFIRM, safety_of  # type: ignore
            cls, why = safety_of(cap_id, params.get("text", params.get("value")))
        except Exception:
            return True, f"Change setting '{cap_id[:40]}' (Agent API unavailable)"
        return (True, why or f"Change setting '{cap_id[:40]}'") if cls == CONFIRM else (False, "")

    win_class = str((active_window or {}).get("class", "")).lower()
    sens_win, sens_lbl = is_sensitive_window(active_window)
    if sens_win and action in ("drag", "type", "key", "recipe", "extract_text"):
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


def agent_typing_active(now_ms: int | None = None) -> bool:
    """True while Pilot itself is typing (actuator.agent_typing writes an expiry in ms)."""
    try:
        if AGENT_TYPING_PATH.is_symlink():
            return False
        raw = AGENT_TYPING_PATH.read_text().strip()
        until = int(raw) if raw.isascii() and raw.isdigit() else 0
    except (OSError, ValueError):
        return False
    return (now_ms if now_ms is not None else int(time.time() * 1000)) <= until


def handle_escape_press() -> bool:
    """
    Fallback handler matching `obuntu-computer-esc` (flock-serialized millisecond epoch in `last-esc`).
    Two Escape presses within 600ms immediately halt the active session without `/dev/input` access!
    """
    if not (ACTIVE_FLAG_PATH.is_file() and not ACTIVE_FLAG_PATH.is_symlink()):
        return False
    if agent_typing_active():
        return False  # wtype's keymap makes Pilot's own typing look like Escape (see agent_typing)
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
      2. Polls Hyprland `j/cursorpos` over direct UNIX socket at ~25 Hz; a deliberate move
         (>= 180 px, held ~200 ms) yields control; small nudges are ignored and re-baselined.
      3. Suspends mouse-takeover during pointer-only Confirmation dialogs & Pause states, and
         re-syncs cursor baseline cleanly before resuming!
    """

    def __init__(self, *, enable_mouse_takeover: bool = True, threshold_px: float = 180.0,
                 pause_on_takeover: bool = False, sustain_polls: int = 5, settle_s: float = 0.6,
                 soft_takeover: bool = False):
        self.enable_mouse_takeover = enable_mouse_takeover
        # soft_takeover (MCP): a deliberate mouse move does not kill the session. It is remembered
        # (take_takeover) so the next mutating call can say "paused, you moved the mouse; continue?"
        # and read-only calls just carry on. The baseline is re-synced either way.
        self.soft_takeover = soft_takeover
        self._takeover_px = 0
        # Pilot: physical input PAUSES the run (user takes over) instead of aborting it;
        # removing the pause flag ("Hand back") resumes with a fresh look at the screen.
        self.pause_on_takeover = pause_on_takeover
        # A take-over needs DELIBERATE movement: >= threshold_px away from where Pilot left the
        # pointer on `sustain_polls` consecutive polls (~200 ms). Small nudges that come to rest
        # for `settle_s` become the new baseline, so they never add up to a take-over.
        self.threshold_px = threshold_px
        self.sustain_polls = max(1, int(sustain_polls))
        self.settle_s = settle_s
        self._over = 0
        self._last_seen: tuple[int, int] | None = None
        self._still_since = 0.0
        # Pilot's own input (pointer moves, clicks, focus changes that make Hyprland warp the
        # cursor, app launches) must never count as the person taking over: while any of it runs,
        # and for a short settle period afterwards, the baseline just follows the pointer.
        self._own = 0
        self._follow_until = 0.0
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

    def take_takeover(self) -> int:
        """Pixels of a person's mouse move noted since the last call (0 = none); clears it and re-baselines."""
        with self._lock:
            px, self._takeover_px = self._takeover_px, 0
        if not self.enable_mouse_takeover:
            return 0
        if px:
            self.sync_cursor_baseline()
            self.follow_cursor_for(1.0)
        return px

    def pause_reason(self) -> str:
        """'takeover' | 'user' | 'needs_foreground' | 'question' | '' (not paused)."""
        if not PAUSE_FLAG_PATH.exists():
            return ""
        try:
            return str(json.loads(PAUSE_FLAG_PATH.read_text()).get("reason", "user"))
        except Exception:
            return "user"

    def pause_info(self) -> dict[str, Any]:
        """The pause flag's JSON ({} when not paused)."""
        if not PAUSE_FLAG_PATH.exists():
            return {}
        try:
            d = json.loads(PAUSE_FLAG_PATH.read_text())
            return d if isinstance(d, dict) else {"reason": "user"}
        except Exception:
            return {"reason": "user"}

    def request_pause(self, reason: str, detail: str = "", **extra: Any) -> None:
        """Hands control to the person (sticky until they hand back). Never resumes on its own."""
        try:
            from . import control
            control.yield_to_user(detail or reason)
        except Exception:
            pass
        try:
            PAUSE_FLAG_PATH.write_text(json.dumps({"ts": time.time(), "reason": reason, "detail": detail[:200], **extra}) + "\n")
            os.chmod(PAUSE_FLAG_PATH, 0o600)
        except Exception:
            pass

    def suspend_mouse_takeover(self, suspended: bool) -> None:
        """Temporarily disables mouse takeover while waiting for the user to click a HUD button."""
        with self._lock:
            self._suspended = suspended
            self._takeover_px = 0
        if not suspended:
            self.sync_cursor_baseline()
            self.follow_cursor_for(2.5)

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
        self.follow_cursor_for(0.8)
        self._thread = threading.Thread(target=self._watch_loop, name="obuntu-cua-override", daemon=True)
        self._thread.start()

    def stop(self) -> None:
        self._stop_ev.set()
        if self._thread is not None:
            self._thread.join(timeout=0.35)
            self._thread = None

    def _judge_movement(self, cur: tuple[int, int], exp: tuple[int, int], now: float) -> int:
        """Returns the distance (px) when the user deliberately moved the pointer, else 0."""
        dist = math.hypot(cur[0] - exp[0], cur[1] - exp[1])
        if cur != self._last_seen:
            self._last_seen, self._still_since = cur, now
        if dist >= self.threshold_px:
            self._over += 1
            if self._over >= self.sustain_polls:
                self._over = 0
                return int(dist)
            return 0
        self._over = 0
        if dist > 0 and now - self._still_since >= self.settle_s:
            with self._lock:  # a small nudge came to rest: adopt it as the new baseline
                if self._expected_pos == exp:
                    self._expected_pos = cur
        return 0

    # ---- Pilot's own input -------------------------------------------------------------
    def begin_own_input(self) -> None:
        with self._lock:
            self._own += 1

    def end_own_input(self, settle_s: float = 0.6) -> None:
        with self._lock:
            self._own = max(0, self._own - 1)
            if self._own == 0:
                self._follow_until = max(self._follow_until, time.monotonic() + settle_s)
            self._over = 0

    @contextlib.contextmanager
    def own_input(self, settle_s: float = 0.6):
        """Wrap anything Pilot does that can move the pointer or change focus."""
        self.begin_own_input()
        try:
            yield
        finally:
            self.end_own_input(settle_s)

    def follow_cursor_for(self, seconds: float) -> None:
        """Let the baseline follow the pointer for a while (after Approve / Continue / start),
        so the hand moving away from a button is not read as taking over."""
        with self._lock:
            self._follow_until = max(self._follow_until, time.monotonic() + seconds)
            self._over = 0

    def _poll(self, now: float, cur: tuple[int, int] | None) -> int:
        """One watch tick. Returns the distance (px) of a deliberate user move, else 0."""
        with self._lock:
            exp, grace, follow, own = self._expected_pos, self._ai_moving_until, self._follow_until, self._own
        if own > 0 or now < follow or exp is None:
            if cur is not None:
                with self._lock:
                    self._expected_pos = cur
                self._last_seen, self._still_since = cur, now
            self._over = 0
            return 0
        if now <= grace or cur is None:
            self._over = 0
            return 0
        return self._judge_movement(cur, exp, now)

    def _watch_loop(self) -> None:
        was_inactive = False
        while not self._stop_ev.is_set():
            if self.aborted:
                return
            with self._lock:
                suspended = self._suspended
            paused = self.is_paused()
            # Another process's approval card (a second MCP server of the same client) also means the
            # person's hand is on the mouse: never read that as a take-over.
            if paused or suspended or CONFIRM_REQ_PATH.exists():
                was_inactive = True
                self._stop_ev.wait(0.05)
                continue
            if was_inactive:
                # Resuming from a pause or an approval card: the person's hand is still on the
                # mouse (they just clicked Continue / Approve). Re-baseline, follow it for a settle
                # period, then lock on.
                self.sync_cursor_baseline()
                self.follow_cursor_for(2.5)
                was_inactive = False

            if self.enable_mouse_takeover:
                verdict = self._poll(time.monotonic(), cursor_pos())
                if verdict:
                    if self.soft_takeover:
                        with self._lock:
                            self._takeover_px = verdict
                        self.sync_cursor_baseline()
                        self.follow_cursor_for(1.0)
                        continue
                    if self.pause_on_takeover:
                        self.request_pause("takeover", f"You moved the mouse ({verdict}px)")
                        continue
                    self.trigger_abort(f"Physical mouse takeover ({verdict}px moved)")
                    return
            self._stop_ev.wait(0.04)  # ~25 Hz direct UNIX socket poll
