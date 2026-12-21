"""Operating-system permission prompts, desk and phone together: the shared half of obuntu-polkit-agent (polkit /
pkexec / system settings / updates), the GUI `sudo -A` askpass helper and `obuntu-phone usb-prompt` (USB device
authorization). All of them:

  * show the prompt at the desk (Obuntu's own form, zenity as a fallback) AND offer it, when allowed, to a paired phone
    as a card on the phone service's permission bus (cards.PermissionBus): the first answer wins and cancels the other;
  * keep working while the screen is locked when "allow while locked" is on (the default, and organisation policy can
    forbid it): the phone is asked, the lock screen is never touched and the desk prompt waits until the person unlocks;
  * take a phone's password only as the phone's end-to-end encrypted blob, bound (AES-GCM AAD) to the card nonce, the
    action id and the polkit cookie, open it into a bytearray here and zero it as soon as it has been used.
No network code: the only channel is the 0600 unix socket of the per-user phone service.
"""
from __future__ import annotations

import json
import os
import pathlib
import queue
import re
import shutil
import socket
import subprocess
import threading
import time
from typing import Any, Callable

from . import core

# Actions that are only ever answered at the desk, never from a phone (disk encryption, accounts, polkit itself,
# Obuntu's enterprise tooling and pkexec of an arbitrary program).
DESK_ONLY_PREFIXES = (
    "org.freedesktop.accounts.",            # users and groups
    "org.freedesktop.policykit.",           # polkit rules and pkexec of unknown programs (org.freedesktop.policykit.exec)
    "org.freedesktop.udisks2.encrypted-",   # disk encryption
    "org.freedesktop.udisks2.modify-device",
    "org.freedesktop.udisks2.format",
    "org.obuntu.enterprise", "com.obuntu.enterprise", "org.obuntu.policy",
)


def phone_allowed_action(action_id: str) -> bool:
    a = (action_id or "").strip().lower()
    return bool(a) and not any(a.startswith(p) for p in DESK_ONLY_PREFIXES)


def zero(b: bytearray | None) -> None:
    if b is not None:
        for i in range(len(b)):
            b[i] = 0


def harden_process() -> None:
    """No core dumps and not ptrace-able: a password may be in memory for a few milliseconds."""
    try:
        import ctypes
        ctypes.CDLL(None).prctl(4, 0, 0, 0, 0)         # PR_SET_DUMPABLE = 0
    except Exception:
        pass
    try:
        import resource
        resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    except Exception:
        pass


# --------------------------------------------------------------------------- the phone side: a client of the permission bus

def bus_path() -> pathlib.Path:
    return core.run_dir() / "perm.sock"


class BusClient:
    """One connection = one prompt session. Events from the phone service arrive on `self.ev`."""

    def __init__(self, path: pathlib.Path | None = None, sock: socket.socket | None = None) -> None:
        self.path, self.sock = path or bus_path(), sock
        self.ev: queue.Queue = queue.Queue()
        self.replies: queue.Queue = queue.Queue()
        self.lock = threading.Lock()
        self.connected = False

    def connect(self) -> bool:
        try:
            if self.sock is None:
                s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                try:
                    s.settimeout(2)
                    s.connect(str(self.path))
                    s.settimeout(None)
                except OSError:
                    s.close()
                    raise
                self.sock = s
        except OSError:
            return False
        self.connected = True
        threading.Thread(target=self._read, daemon=True).start()
        return True

    def _read(self) -> None:
        assert self.sock is not None
        try:
            f = self.sock.makefile("rb")
            for line in f:
                try:
                    m = json.loads(line)
                except ValueError:
                    continue
                if isinstance(m, dict):
                    (self.replies if m.get("event") in ("accepted", "refused") else self.ev).put(m)
        except OSError:
            pass
        self.connected = False
        self.ev.put({"event": "gone"})
        self.replies.put({"event": "refused", "why": "gone"})

    def _send(self, obj: dict) -> bool:
        if not self.connected or self.sock is None:
            return False
        try:
            with self.lock:
                self.sock.sendall(json.dumps(obj, separators=(",", ":")).encode() + b"\n")
            return True
        except OSError:
            return False

    def post(self, card: dict, wait: float = 5.0) -> tuple[bool, str]:
        while not self.replies.empty():
            self.replies.get_nowait()
        if not self._send(dict(card, op="post")):
            return False, "not connected"
        try:
            r = self.replies.get(timeout=wait)
        except queue.Empty:
            return False, "no answer"
        return r.get("event") == "accepted", str(r.get("why", ""))

    def result(self, ok: bool, error: str = "") -> None:
        self._send({"op": "result", "ok": bool(ok), "error": error[:120]})

    def withdraw(self) -> None:
        self._send({"op": "withdraw"})

    def close(self) -> None:
        self.connected = False
        try:
            if self.sock:
                try:
                    self.sock.shutdown(socket.SHUT_RDWR)      # the reader thread holds a reference: close() alone would not end the connection
                except OSError:
                    pass
                self.sock.close()
        except OSError:
            pass


# --------------------------------------------------------------------------- the desk side

def _shell_cfg() -> str:
    user = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", str(pathlib.Path.home() / ".config"))) / "quickshell/obuntu/shell.qml"
    return str(user) if user.is_file() else "/usr/share/obuntu/quickshell/shell.qml"


class DeskUnavailable(Exception):
    """Neither Obuntu's form nor zenity can show a prompt here (the phone may still be able to)."""


class DeskPrompt:
    """Obuntu's own form (obuntu-form) when its shell is running, zenity otherwise; cancellable from another thread.
    A desk password comes back through a pipe as bytes and is turned into a bytearray at once."""

    def __init__(self, popen: Callable[..., Any] = subprocess.Popen, which: Callable[[str], str | None] = shutil.which,
                 run: Callable[..., Any] = subprocess.run) -> None:
        self.popen, self.which, self.run = popen, which, run
        self.proc: Any = None
        self.cancelled = threading.Event()
        self.lock = threading.Lock()

    def _spawn(self, argv: list[str]) -> tuple[int, bytes]:
        with self.lock:
            if self.cancelled.is_set():
                return 1, b""
            self.proc = self.popen(argv, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL)
            proc = self.proc
        out, _ = proc.communicate()
        return proc.returncode, out or b""

    def password(self, title: str, text: str, label: str = "Password") -> bytearray | None:
        if self.which("obuntu-form"):
            spec = {"title": title, "text": text, "icon": "lock", "ok": "Authenticate", "cancel": "Cancel", "keep_open": True,
                    "fields": [{"id": "password", "type": "password", "label": label}]}
            rc, out = self._spawn(["obuntu-form", "--get", "password", json.dumps(spec)])
            if rc != 2:
                return bytearray(out.rstrip(b"\n")) if rc == 0 and out.strip(b"\n") else None
        if self.which("zenity"):
            rc, out = self._spawn(["zenity", "--password", f"--title={title}", f"--text={text}"])
            return bytearray(out.rstrip(b"\n")) if rc == 0 and out.strip(b"\n") else None
        raise DeskUnavailable

    def confirm(self, title: str, text: str, ok: str = "Allow") -> bool | None:
        """True = yes, False = no / cancelled; DeskUnavailable when there is no way to ask."""
        if self.which("obuntu-form"):
            rc, _ = self._spawn(["obuntu-form", "--confirm", title, text, ok])
            if rc in (0, 1):
                return rc == 0
        if self.which("zenity"):
            rc, _ = self._spawn(["zenity", "--question", f"--title={title}", f"--text={text}", f"--ok-label={ok}"])
            return rc == 0
        raise DeskUnavailable

    def cancel(self) -> None:
        self.cancelled.set()
        with self.lock:
            proc = self.proc
        if proc is not None:
            try:
                proc.terminate()
            except Exception:
                pass
        if self.which("qs"):
            try:
                self.run(["qs", "-p", _shell_cfg(), "ipc", "call", "form", "cancel"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=3)
            except Exception:
                pass


# --------------------------------------------------------------------------- one round: desk and phone, first answer wins

class Answer:
    """source: desk | phone; kind: value (a password in `value`) | decision (`allow`) | cancel | timeout"""

    def __init__(self, source: str, kind: str, value: bytearray | None = None, allow: bool | None = None, device: str = "") -> None:
        self.source, self.kind, self.value, self.allow, self.device = source, kind, value, allow, device


def ask_round(*, card: dict | None, desk_fn: Callable[[DeskPrompt], Any], desk: DeskPrompt, client: BusClient | None,
              decrypt: Callable[[str], bytearray | None] | None = None, cancel: threading.Event | None = None,
              locked: Callable[[], bool] = core.screen_locked,
              locked_ok: Callable[[], tuple[bool, str]] = core.locked_prompts_allowed,
              timeout: float | None = None, poll: float = 0.1) -> Answer:
    """Show the prompt at the desk (`desk_fn(desk)` blocks and returns a bytearray password, a bool or None) and, when
    `card` is given and the bus takes it, on the phone. Returns the first answer. The other side is cancelled before
    this returns. A phone's password is opened with `decrypt` and returned in `Answer.value`; call `client.result()`
    after you have checked it. While locked, the phone is still asked (if allowed) and the desk form waits for unlock."""
    cancel = cancel or threading.Event()
    desk.cancelled.clear()
    phone = bool(card and client and client.connected and client.post(card)[0])
    box: queue.Queue = queue.Queue()
    stop = threading.Event()

    def run_desk() -> None:
        while phone and locked() and not stop.is_set():      # the lock screen keeps its keyboard: the desk form waits
            time.sleep(poll)
        if stop.is_set():
            return
        try:
            box.put(("desk", desk_fn(desk)))
        except DeskUnavailable:
            box.put(("nodesk", None))
        except Exception:
            box.put(("desk", None))

    th = threading.Thread(target=run_desk, daemon=True)
    th.start()
    deadline = time.monotonic() + timeout if timeout else None
    last_lock = 0.0

    def finish(ans: Answer) -> Answer:
        stop.set()
        if ans.source != "desk":
            desk.cancel()
        if phone and ans.source != "phone":
            client.withdraw()                                  # type: ignore[union-attr]
        th.join(timeout=3)
        return ans

    try:
        while True:
            if cancel.is_set():
                return finish(Answer("host", "cancel"))
            if deadline and time.monotonic() > deadline:
                return finish(Answer("host", "timeout"))
            if phone and time.monotonic() - last_lock > 0.5:
                last_lock = time.monotonic()
                if locked() and not locked_ok()[0]:            # the person (or organisation) turned phone prompts off while locked
                    client.withdraw()                          # type: ignore[union-attr]
                    phone = False
            try:
                src, val = box.get(timeout=poll)
            except queue.Empty:
                src = ""
            if src == "nodesk" and not phone:
                return finish(Answer("host", "cancel"))
            if src == "desk":
                if isinstance(val, bytearray):
                    return finish(Answer("desk", "value", value=val))
                if val is True:
                    return finish(Answer("desk", "decision", allow=True))
                if val is False:
                    return finish(Answer("desk", "decision", allow=False))
                return finish(Answer("desk", "cancel"))
            if not phone or client is None:
                continue
            try:
                m = client.ev.get_nowait()
            except queue.Empty:
                continue
            e = m.get("event")
            if e == "password" and decrypt:
                pw = decrypt(str(m.get("ct", "")))
                if pw is None:
                    client.result(False, "That could not be read. Try again.")
                    continue
                return finish(Answer("phone", "value", value=pw, device=str(m.get("device", ""))))
            if e == "decision":
                return finish(Answer("phone", "decision", allow=m.get("decision") == "approve", device=str(m.get("device", ""))))
            if e == "cancel":
                return finish(Answer("phone", "cancel", device=str(m.get("device", ""))))
            if e in ("gone", "expired"):
                phone = False                                  # the desk prompt carries on
    finally:
        stop.set()


# --------------------------------------------------------------------------- USB device authorization (USBGuard hook)

_USB_CLASSES = {"01": "audio", "03": "keyboard / mouse (HID)", "06": "camera", "07": "printer", "08": "storage", "09": "hub", "0e": "video",
                "e0": "wireless", "ff": "vendor-specific"}
_RULE_TOKEN = re.compile(r'(id|serial|name|hash|parent-hash|via-port|with-interface|with-connect-type)\s+("([^"]*)"|\{([^}]*)\}|(\S+))')


def parse_usb_rule(rule: str) -> dict[str, Any]:
    """The fields of a USBGuard device rule / event line: id VID:PID, serial, name, hash, via-port, with-interface (list)."""
    out: dict[str, Any] = {}
    for m in _RULE_TOKEN.finditer(rule or ""):
        key = m.group(1)
        val = m.group(3) if m.group(3) is not None else (m.group(4) if m.group(4) is not None else m.group(5))
        out[key] = val.split() if key == "with-interface" and val is not None else val
    return out


def _clean(text: str, n: int) -> str:
    return core.redact_text(re.sub(r"[^\x20-\x7e]", "", str(text or "")))[:n]


def usb_card(dev: dict[str, Any], card_id: str, timeout: float) -> tuple[dict[str, Any], str, str]:
    """(bus card, desk title, desk text) for a USB device. A device that says it is a keyboard gets a plain warning:
    a malicious one could type commands the moment it is allowed."""
    ifaces = [str(i) for i in (dev.get("with-interface") or [])]
    classes = sorted({_USB_CLASSES.get(i.split(":")[0].lower(), "") for i in ifaces} - {""})
    keyboard = any(i.lower().startswith("03:01:01") for i in ifaces)
    name = _clean(dev.get("name") or "Unknown USB device", 60)
    serial = str(dev.get("serial") or "")
    details = [{"label": "Name", "value": name}, {"label": "ID", "value": _clean(dev.get("id", "unknown"), 20)}]
    if classes:
        details.append({"label": "Type", "value": ", ".join(classes)})
    if dev.get("via-port"):
        details.append({"label": "Port", "value": _clean(dev["via-port"], 20)})
    if serial:
        details.append({"label": "Serial", "value": "..." + _clean(serial, 40)[-4:]})
    warn = "It says it is a keyboard. Allow it only if you just plugged in a keyboard." if keyboard else ""
    card = {"kind": "usb-auth", "id": card_id, "summary": f"A USB device wants access: {name}", "action_id": "usb.authorize",
            "program": "kernel / USBGuard", "details": details, "warn": warn, "allow_label": "Allow", "deny_label": "Block",
            "deadline": time.time() + timeout}
    text = f"{name} ({_clean(dev.get('id', 'unknown'), 20)})" + (f"\nType: {', '.join(classes)}" if classes else "") + (f"\n\n{warn}" if warn else "")
    return card, "New USB device", text


def usb_prompt(dev: dict[str, Any], *, timeout: float = 30.0, desk: DeskPrompt | None = None, client: BusClient | None = None,
               locked: Callable[[], bool] = core.screen_locked, locked_ok: Callable[[], tuple[bool, str]] = core.locked_prompts_allowed) -> bool:
    """Allow (True) or block (False) one USB device; asks the desk and the paired phone, first answer wins, and blocks
    when nobody answers in `timeout` seconds. Never allows by default."""
    desk = desk or DeskPrompt()
    if client is None:
        client = BusClient()
        client.connect()
    card, title, text = usb_card(dev, core.b64u(os.urandom(12)), timeout)
    try:
        ans = ask_round(card=card, desk_fn=lambda d: d.confirm(title, text, "Allow"), desk=desk, client=client, timeout=timeout,
                        locked=locked, locked_ok=locked_ok)
        return ans.kind == "decision" and bool(ans.allow)
    finally:
        client.close()
