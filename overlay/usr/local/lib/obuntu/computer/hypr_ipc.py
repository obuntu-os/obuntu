"""
Zero-Fork Direct Hyprland UNIX Socket IPC Client.
Connects directly to $XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/.socket.sock
(~0.5ms per call, zero fork/exec overhead — enables 25 Hz physical mouse takeover detection).
"""
from __future__ import annotations

import json
import os
import pathlib
import shutil
import socket
import subprocess
from typing import Any


def socket_path(name: str = ".socket.sock") -> str | None:
    sig = os.environ.get("HYPRLAND_INSTANCE_SIGNATURE", "").strip()
    if not sig:
        return None
    xdg = os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")
    p = pathlib.Path(xdg) / "hypr" / sig / name
    if p.exists():
        return str(p)
    p2 = pathlib.Path("/tmp/hypr") / sig / name
    return str(p2) if p2.exists() else None


def hypr_request(cmd: str, *, as_json: bool = True, timeout: float = 0.8) -> Any:
    """Sends a single request directly over Hyprland's UNIX socket (falls back to hyprctl if needed)."""
    sp = socket_path(".socket.sock")
    if sp:
        try:
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
                s.settimeout(timeout)
                s.connect(sp)
                prefix = "j/" if as_json else "/"
                s.sendall((prefix + cmd).encode("utf-8"))
                chunks: list[bytes] = []
                while True:
                    chunk = s.recv(65536)
                    if not chunk:
                        break
                    chunks.append(chunk)
                raw = b"".join(chunks).decode("utf-8", errors="replace").strip()
                return (json.loads(raw) if raw else None) if as_json else raw
        except Exception:
            pass

    if shutil.which("hyprctl"):
        try:
            parts = cmd.split(None, 2)
            if parts and parts[0] == "dispatch" and len(parts) >= 2:
                argv = ["hyprctl", "dispatch", parts[1]]
                if len(parts) == 3:
                    argv.append(parts[2])
            else:
                argv = ["hyprctl", *cmd.split()]
            if as_json:
                argv.append("-j")
            r = subprocess.run(argv, capture_output=True, text=True, timeout=timeout + 0.5)
            if r.returncode == 0:
                out = r.stdout.strip()
                return (json.loads(out) if out else None) if as_json else out
        except Exception:
            pass
    return None


def hypr_dispatch(args: str, timeout: float = 1.0) -> tuple[bool, str]:
    res = hypr_request(f"dispatch {args}", as_json=False, timeout=timeout)
    if isinstance(res, str) and (res == "ok" or res.lower().startswith("ok")):
        return True, res
    return False, str(res or "hyprland dispatch failed")


def cursor_pos() -> tuple[int, int] | None:
    d = hypr_request("cursorpos", as_json=True, timeout=0.35)
    if isinstance(d, dict) and "x" in d and "y" in d:
        return int(d["x"]), int(d["y"])
    return None
