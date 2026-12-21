"""
Client for obuntu-agentd (the optional Obuntu agent layer).

The daemon serves JSON lines on $XDG_RUNTIME_DIR/obuntu/agentd.sock (mode 0600, same user only).
Perception and the actuator call `available()` first and fall back to their direct path
(Hyprland IPC + a fresh AT-SPI walk) whenever the daemon is off, unreachable or slow.

    from computer import agentd_client as ad
    if ad.available():
        snap = ad.call("snapshot", max_elements=40)
        ad.wait_for({"window": {"class": "org.gnome.TextEditor"}, "state": "focused"}, within=5)
"""
from __future__ import annotations

import json
import os
import pathlib
import socket
import stat
import time
from typing import Any

from . import Rect, UIElement

SOCKET_REL = "obuntu/agentd.sock"
_avail_cache: tuple[float, bool] = (0.0, False)
_AVAIL_TTL = 2.0


class AgentdError(RuntimeError):
    pass


def socket_path() -> pathlib.Path:
    xdg = os.environ.get("XDG_RUNTIME_DIR", "").strip() or f"/run/user/{os.getuid()}"
    return pathlib.Path(xdg) / SOCKET_REL


def _socket_trusted(p: pathlib.Path) -> bool:
    """Only talk to a socket owned by this user and not reachable by anyone else."""
    try:
        st = p.lstat()
    except OSError:
        return False
    return stat.S_ISSOCK(st.st_mode) and st.st_uid == os.getuid() and not (st.st_mode & 0o077)


def available(*, refresh: bool = False) -> bool:
    """True when obuntu-agentd is running for this user. Cached for 2 s; never true inside the
    daemon itself (OBUNTU_AGENTD_SELF) or when OBUNTU_AGENTD=0 forces the direct path."""
    global _avail_cache
    if os.environ.get("OBUNTU_AGENTD_SELF") == "1" or os.environ.get("OBUNTU_AGENTD", "") == "0":
        return False
    now = time.monotonic()
    if not refresh and now - _avail_cache[0] < _AVAIL_TTL:
        return _avail_cache[1]
    ok = False
    p = socket_path()
    if _socket_trusted(p):
        try:
            ok = bool(call("ping", timeout=0.3).get("ok"))
        except Exception:
            ok = False
    _avail_cache = (now, ok)
    return ok


def call(method: str, *, timeout: float = 2.0, path: pathlib.Path | str | None = None, **params: Any) -> dict[str, Any]:
    """One request, one JSON answer. Raises AgentdError when the daemon cannot be reached."""
    p = pathlib.Path(path) if path else socket_path()
    if not _socket_trusted(p):
        raise AgentdError("agentd socket missing or not private")
    req = json.dumps({"method": method, "params": params}, separators=(",", ":")) + "\n"
    try:
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
            s.settimeout(timeout)
            s.connect(str(p))
            s.sendall(req.encode("utf-8"))
            return _read_answer(s, timeout)
    except AgentdError:
        raise
    except (OSError, ValueError) as e:
        raise AgentdError(f"agentd: {type(e).__name__}") from None


def _read_answer(s: socket.socket, timeout: float) -> dict[str, Any]:
    buf = b""
    deadline = time.monotonic() + timeout
    while b"\n" not in buf:
        left = deadline - time.monotonic()
        if left <= 0:
            raise AgentdError("agentd: timeout")
        s.settimeout(left)
        chunk = s.recv(65536)
        if not chunk:
            break
        buf += chunk
        if len(buf) > 16 * 1024 * 1024:
            raise AgentdError("agentd: answer too large")
    line = buf.split(b"\n", 1)[0]
    if not line:
        raise AgentdError("agentd: empty answer")
    d = json.loads(line.decode("utf-8"))
    if not isinstance(d, dict):
        raise AgentdError("agentd: bad answer")
    return d


def element_from_wire(d: dict[str, Any]) -> UIElement:
    """A daemon element (global coordinates) as a perception UIElement that acts through the daemon."""
    rc = d.get("rect") or {}
    ref = d.get("atspi_ref")
    return UIElement(
        id=str(d.get("id", "")),
        role=str(d.get("role", "widget")),
        name=str(d.get("name", "")),
        rect=Rect(int(rc.get("x", 0)), int(rc.get("y", 0)), int(rc.get("w", 0)), int(rc.get("h", 0))),
        source="atspi",
        value=str(d.get("value", "")),
        focused=bool(d.get("focused", False)),
        checked=d.get("checked"),
        sensitive=bool(d.get("sensitive", False)),
        editable=bool(d.get("editable", False)),
        clickable=bool(d.get("clickable", True)),
        score=float(d.get("score", 0.0) or 0.0),
        _atspi_ref=(str(ref[0]), str(ref[1])) if isinstance(ref, list) and len(ref) == 2 else None,
        _agentd_ref=str(d["ref"]) if d.get("ref") else None,
    )


def wait_for(condition: dict[str, Any], within: float = 5.0) -> dict[str, Any]:
    """Event-driven wait (no polling): returns {"ok": True, "matched": ...} as soon as the
    condition holds, or {"ok": False, "error": "timeout"} after `within` seconds."""
    return call("wait_for", timeout=float(within) + 1.5, condition=condition, within=float(within))
