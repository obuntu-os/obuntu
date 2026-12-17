"""obuntu-winapp VM fallback: a light Windows VM, started on demand, shown as seamless per-app windows.

  podman (root, the obuntu-winvm.service unit) runs the dockur/windows image: KVM + QEMU live inside that container,
  so the host needs only podman and /dev/kvm. The container publishes RDP on 127.0.0.1 only (no web viewer, no VNC),
  has no GPU, is capped at 2 vCPU / 4 GB RAM by default, and is paused then stopped when no app has been open for a while.
  FreeRDP (RemoteApp) shows each Windows program as its own window. Windows itself is yours: bring your own ISO or let
  the image fetch Microsoft's installer; you need your own licence. Nothing here bundles Windows or a product key.

Everything that builds a command line is a pure function, so tests prove it without podman, KVM or Windows.
"""
from __future__ import annotations

import json
import os
import pathlib
import re
import secrets
import socket
import time

from . import core

UNIT = "obuntu-winvm.service"
CONTAINER = "obuntu-winvm"
DEFAULT_IMAGE = "ghcr.io/dockur/windows"
RDP_PORT = 3389

DEFAULTS = {
    "image": DEFAULT_IMAGE, "image_digest": "",     # set a sha256:… digest to pin the image (Doctor warns when unpinned)
    "version": "11", "language": "English",
    "cpus": 2, "ram_gb": 4, "disk_gb": 64,
    "iso": "",                                     # your own Windows ISO (path); empty = the image fetches Microsoft's
    "idle_pause_min": 5, "idle_stop_min": 30,       # 0 = never
    "rdp_port": RDP_PORT, "username": "obuntu",
}
LIMITS = {"cpus": (1, 8), "ram_gb": (2, 32), "disk_gb": (32, 1024), "idle_pause_min": (0, 1440), "idle_stop_min": (0, 10080),
          "rdp_port": (1024, 65535)}
VERSIONS = ("11", "11l", "11e", "10", "10l", "10e", "8e", "7u", "ltsc10", "ltsc11")   # dockur's VERSION names


def paths() -> dict:
    return {"cfg": core.sysp("/etc/obuntu/winapps/vm.json"), "env": core.sysp("/etc/obuntu/winapps/vm.env"),
            "oem": core.sysp("/etc/obuntu/winapps/oem"), "storage": core.sysp("/var/lib/obuntu/winvm"),
            "state": core.sysp("/run/obuntu/winvm/state.json")}


def validate_config(raw: dict) -> tuple[dict, list[str]]:
    """Clean a VM config: unknown keys dropped, numbers inside the limits."""
    cfg, errs = dict(DEFAULTS), []
    for k, v in (raw or {}).items():
        if k not in DEFAULTS:
            continue
        if k in LIMITS:
            lo, hi = LIMITS[k]
            if not isinstance(v, int) or isinstance(v, bool) or not lo <= v <= hi:
                errs.append(f"{k} must be a whole number from {lo} to {hi}")
                continue
        elif not isinstance(v, str):
            errs.append(f"{k} must be text")
            continue
        cfg[k] = v
    if not re.fullmatch(r"[a-z0-9][a-z0-9./_-]{1,127}", cfg["image"]):
        errs.append("image is not a valid image name")
    if cfg["image_digest"] and not re.fullmatch(r"sha256:[0-9a-f]{64}", cfg["image_digest"]):
        errs.append("image_digest must look like sha256:<64 hex digits>")
    if cfg["version"] not in VERSIONS:
        errs.append("version must be one of " + ", ".join(VERSIONS))
    if cfg["iso"] and not (cfg["iso"].startswith("/") and re.fullmatch(r"[A-Za-z0-9 ._/+@-]+\.iso", cfg["iso"]) and ".." not in cfg["iso"]):
        errs.append("iso must be the full path of a .iso file")
    if not re.fullmatch(r"[A-Za-z][A-Za-z0-9_-]{0,19}", cfg["username"]):
        errs.append("username must be letters and digits")
    if not re.fullmatch(r"[A-Za-z ]{2,30}", cfg["language"]):
        errs.append("language must be a language name such as English")
    if cfg["idle_pause_min"] and cfg["idle_stop_min"] and cfg["idle_stop_min"] <= cfg["idle_pause_min"]:
        errs.append("idle_stop_min must be longer than idle_pause_min (or 0)")
    return cfg, errs


def image_ref(cfg: dict) -> str:
    return f"{cfg['image']}@{cfg['image_digest']}" if cfg["image_digest"] else cfg["image"]


def podman_run_argv(cfg: dict, podman: str = "/usr/bin/podman") -> list[str]:
    """The container command line. By construction: only /dev/kvm and /dev/net/tun are passed in (never /dev/dri or any
    GPU), no --privileged, ports bound to 127.0.0.1 only, the password only in a root-only env file (never on the
    command line), CPU/RAM hard caps."""
    p = paths()
    a = [podman, "run", "--rm", "--replace", "--name", CONTAINER,
         "--device", "/dev/kvm", "--device", "/dev/net/tun", "--cap-add", "NET_ADMIN",
         "--cpus", str(cfg["cpus"]), "--memory", f"{cfg['ram_gb'] + 1}g", "--memory-swap", f"{cfg['ram_gb'] + 1}g",
         "--pids-limit", "4096", "--security-opt", "no-new-privileges",
         "--stop-timeout", "120",
         "--publish", f"127.0.0.1:{cfg['rdp_port']}:3389/tcp", "--publish", f"127.0.0.1:{cfg['rdp_port']}:3389/udp",
         "--env-file", str(p["env"]),
         "--env", f"VERSION={cfg['version']}", "--env", f"LANGUAGE={cfg['language']}",
         "--env", f"CPU_CORES={cfg['cpus']}", "--env", f"RAM_SIZE={cfg['ram_gb']}G", "--env", f"DISK_SIZE={cfg['disk_gb']}G",
         "--env", "GPU=N",
         "--volume", f"{p['storage']}:/storage", "--volume", f"{p['oem']}:/oem:ro"]
    if cfg["iso"]:
        a += ["--volume", f"{cfg['iso']}:/boot.iso:ro"]
    return a + [image_ref(cfg)]


def env_file_text(username: str, password: str) -> str:
    return f"USERNAME={username}\nPASSWORD={password}\n"


def new_password() -> str:
    return secrets.token_urlsafe(18).replace("-", "x").replace("_", "y")


OEM_INSTALL_BAT = r"""@echo off
rem Obuntu: let programs open as seamless windows (RemoteApp) without a Windows desktop. Runs once at first boot.
reg add "HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Terminal Server\TSAppAllowList" /v fDisabledAllowList /t REG_DWORD /d 1 /f
reg add "HKLM\SYSTEM\CurrentControlSet\Control\Terminal Server" /v fDenyTSConnections /t REG_DWORD /d 0 /f
reg add "HKLM\SYSTEM\CurrentControlSet\Control\Terminal Server" /v fSingleSessionPerUser /t REG_DWORD /d 0 /f
reg add "HKLM\SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services" /v fAllowUnlistedRemotePrograms /t REG_DWORD /d 1 /f
reg add "HKLM\SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services" /v fDisableCpm /t REG_DWORD /d 0 /f
powercfg /change standby-timeout-ac 0
powercfg /change monitor-timeout-ac 0
"""


# --------------------------------------------------------------------------- idle logic

def count_rdp_connections(proc_net_tcp: str, port: int) -> int:
    """Established TCP connections whose far end is the VM's RDP port (read from /proc/net/tcp, no root needed)."""
    n = 0
    hexport = f"{port:04X}"
    for line in proc_net_tcp.splitlines()[1:]:
        f = line.split()
        if len(f) > 3 and f[3] == "01" and f[2].rsplit(":", 1)[-1].upper() == hexport:
            n += 1
    return n


def idle_decision(state: dict, now: float, cfg: dict) -> str:
    """What the idle watcher should do now: "none" | "pause" | "stop". state: {ready, paused, conns, last_active}.
    Never touches a VM that is still installing Windows (not ready) or has an app open."""
    if not state.get("ready") or state.get("conns", 0) > 0:
        return "none"
    idle = now - state.get("last_active", now)
    stop, pause = cfg["idle_stop_min"] * 60, cfg["idle_pause_min"] * 60
    if stop and idle >= stop:
        return "stop"
    if pause and idle >= pause and not state.get("paused"):
        return "pause"
    return "none"


def write_state(st: dict) -> None:
    core.atomic_write(paths()["state"], json.dumps(st) + "\n", 0o644)


def read_state() -> dict:
    st = core.read_json(paths()["state"], {})
    return st if isinstance(st, dict) else {}


# --------------------------------------------------------------------------- readiness and the RDP client

X224_REQUEST = bytes.fromhex("030000130ee000000000000100080003000000")   # RDP connection request (19 bytes)


def rdp_ready(host: str, port: int, timeout: float = 3.0) -> bool:
    """True when something answers an RDP connection request (Windows is up and Remote Desktop is on)."""
    try:
        with socket.create_connection((host, port), timeout=timeout) as s:
            s.settimeout(timeout)
            s.sendall(X224_REQUEST)
            reply = s.recv(16)
            return len(reply) >= 4 and reply[0] == 3 and reply[1] == 0
    except OSError:
        return False


def wait_ready(host: str, port: int, seconds: int, tick=None, sleep=time.sleep, ready=rdp_ready) -> bool:
    end = time.monotonic() + seconds
    while True:
        if ready(host, port):
            return True
        if time.monotonic() >= end:
            return False
        if tick:
            tick()
        sleep(2)


def freerdp_bin() -> str | None:
    import shutil
    for b in ("xfreerdp3", "xfreerdp"):
        if shutil.which(b):
            return b
    return None


def rdp_scale(scale: float) -> int:
    return 100 if scale < 1.2 else 140 if scale < 1.6 else 180


def rdp_argv(app: dict, vm_cfg: dict, user_cfg: dict, binary: str = "xfreerdp3", share: str = "",
             files: list[str] | None = None, scale: float = 1.0) -> list[str]:
    """FreeRDP command line for one RemoteApp window. Never carries the password: the caller feeds "/p:..." through
    the file descriptor named by /args-from:fd:N (see rdp_stdin_args). One folder is shared only when opening a file."""
    cmd = app.get("vm_cmd") or app["exe"]
    ra = f"program:{cmd},name:{app['name']}"
    if files:
        ra += ',cmd:"' + " ".join(f"\\\\tsclient\\obuntu\\{pathlib.Path(f).name}" for f in files) + '"'
    a = [binary, f"/v:127.0.0.1:{vm_cfg['rdp_port']}", f"/u:{vm_cfg['username']}", f"/app:{ra}",
         f"/wm-class:{app.get('wmclass') or core.entry_name(app['id'])}", "/cert:tofu",
         "/dynamic-resolution", f"/scale:{rdp_scale(scale)}", "/gfx", "+auto-reconnect", "/log-level:ERROR",
         "-wallpaper", "-themes", "-grab-keyboard"]
    if user_cfg.get("vm", {}).get("sound", True):
        a.append("/sound:sys:pulse")
    a.append("+clipboard" if user_cfg.get("vm", {}).get("clipboard", False) else "-clipboard")
    if share:
        a.append(f"/drive:obuntu,{share}")
    return a


def rdp_stdin_args(password: str) -> str:
    return f"/p:{password}\n"


def save_user_password(password: str) -> None:
    core.atomic_write(core.config_dir() / "vm-password", password + "\n", 0o600)


def load_user_password() -> str:
    try:
        return (core.config_dir() / "vm-password").read_text().strip()
    except OSError:
        return ""
