"""Phone screen control, Android DeX virtual desktop mode, and iOS AirPlay mirroring.

On-demand only: scrcpy/adb (Android) and uxplay/libimobiledevice-utils (iOS) are never pulled
into the base image; they are installed via pkexec apt-get only when the user asks.

Android (scrcpy 3.x + adb):
  - Normal mirror with full mouse, keyboard, clipboard, and audio forwarding (Wayland native).
  - DeX / Desktop mode via ``--new-display=<res>/<dpi>`` (scrcpy 3.3+ on Android 10+).
  - Wireless ADB pairing and connection restricted strictly to private/Tailscale IPs and
    ``.ts.net`` hostnames (public internet targets are refused).

iOS (uxplay 1.73+ AirPlay receiver + libimobiledevice-utils):
  - Mirrors iPhone/iPad video and audio directly into an Obuntu window via Control Center ->
    Screen Mirroring.
  - Explicitly reports ``control: False, mirror: True, audio: True`` because iOS restricts
    remote touch injection to Apple's proprietary macOS-only protocol (while Obuntu Companion
    handles bidirectional approvals, root/permission prompts, notifications, and Taildrop).
"""
from __future__ import annotations

import datetime
import ipaddress
import json
import os
import pathlib
import re
import shutil
import signal
import subprocess
import time
from typing import Any, Callable

from companion import core

DEFAULT_RESOLUTION = "1920x1080"
DEFAULT_DPI = 240
DEFAULT_AIRPLAY_NAME = "Obuntu"

ANDROID_PACKAGES = ("scrcpy", "adb")
IOS_PACKAGES = ("uxplay", "libimobiledevice-utils")

ANDROID_CAPABILITIES: dict[str, Any] = {
    "platform": "android",
    "mirror": True,
    "control": True,
    "dex": True,
    "audio": True,
    "clipboard": True,
    "note": "Full mouse, keyboard and clipboard control plus DeX virtual desktop display via scrcpy 3.x.",
}

IOS_CAPABILITIES: dict[str, Any] = {
    "platform": "ios",
    "mirror": True,
    "control": False,
    "dex": False,
    "audio": True,
    "clipboard": False,
    "note": (
        "iOS restricts remote touch and keyboard injection to Apple's proprietary macOS-only protocol. "
        "Obuntu mirrors iOS video and audio via AirPlay (uxplay), while Obuntu Companion handles full "
        "bidirectional approvals, root/permission prompts, notifications, and Taildrop."
    ),
}

_SERIAL_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._:\-\[\]]{0,127}$")
_RES_RE = re.compile(r"^(\d{3,4})x(\d{3,4})$")
_TS_HOST_RE = re.compile(r"^(?=.{1,253}$)(?:[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?\.)+ts\.net$")
_PAIR_CODE_RE = re.compile(r"^\d{4,12}$")
_SAFE_NAME_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9 _.-]{0,63}$")
_UDID_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_-]{3,80}$")
_BAD_SHELL_CHARS = re.compile(r"[;&|`$<>\\'\"]|\s")

Runner = Callable[[list[str], float], tuple[int, str, str]]
Which = Callable[[str], str | None]
Spawner = Callable[[list[str], dict[str, str]], int]


# --------------------------------------------------------------------------- paths & config

def config_path(override: pathlib.Path | None = None) -> pathlib.Path:
    if override is not None:
        override.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        return override
    d = core._xdg("XDG_CONFIG_HOME", ".config") / "obuntu"
    d.mkdir(parents=True, exist_ok=True, mode=0o700)
    os.chmod(d, 0o700)
    return d / "phone-screen.json"


def state_path(override: pathlib.Path | None = None) -> pathlib.Path:
    if override is not None:
        override.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
        return override
    return core.run_dir() / "screen.json"


def load_screen_config(path: pathlib.Path | None = None) -> dict[str, Any]:
    """Load saved wireless ADB endpoints from ~/.config/obuntu/phone-screen.json."""
    p = config_path(path)
    out: dict[str, Any] = {"wireless_endpoints": []}
    try:
        raw = json.loads(p.read_text())
    except (OSError, ValueError):
        return out
    if not isinstance(raw, dict):
        return out
    seen: set[str] = set()
    eps = raw.get("wireless_endpoints")
    if not isinstance(eps, list):
        return out
    for item in eps[:16]:
        if isinstance(item, str):
            hp, name, added = item, "", ""
        elif isinstance(item, dict):
            hp = str(item.get("host_port", ""))
            name = str(item.get("name", ""))[:64]
            added = str(item.get("added", ""))[:32]
        else:
            continue
        try:
            norm = validate_wireless_host(hp)
        except ValueError:
            continue
        if norm in seen:
            continue
        seen.add(norm)
        out["wireless_endpoints"].append({"host_port": norm, "name": sanitize_title(name, ""), "added": added})
    return out


def save_screen_config(cfg: dict[str, Any], path: pathlib.Path | None = None) -> None:
    p = config_path(path)
    clean_eps = []
    seen: set[str] = set()
    for item in (cfg.get("wireless_endpoints") or [])[:16]:
        if not isinstance(item, dict):
            continue
        try:
            norm = validate_wireless_host(str(item.get("host_port", "")))
        except ValueError:
            continue
        if norm in seen:
            continue
        seen.add(norm)
        clean_eps.append({
            "host_port": norm,
            "name": sanitize_title(str(item.get("name", "")), ""),
            "added": str(item.get("added", ""))[:32],
        })
    with core._Lock(p):
        core.write_private(p, json.dumps({"wireless_endpoints": clean_eps}, indent=1).encode())


def save_wireless_endpoint(host_port: str, name: str = "", path: pathlib.Path | None = None,
                           allow_loopback: bool = False) -> str:
    """Persist a validated wireless ADB endpoint in ~/.config/obuntu/phone-screen.json."""
    norm = validate_wireless_host(host_port, allow_loopback=allow_loopback)
    p = config_path(path)
    with core._Lock(p):
        cfg = load_screen_config(p)
        now = datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds")
        clean_name = sanitize_title(name, "")
        updated = False
        for ep in cfg["wireless_endpoints"]:
            if ep["host_port"] == norm:
                if clean_name:
                    ep["name"] = clean_name
                ep["added"] = ep.get("added") or now
                updated = True
                break
        if not updated:
            cfg["wireless_endpoints"].append({"host_port": norm, "name": clean_name, "added": now})
        core.write_private(p, json.dumps({"wireless_endpoints": cfg["wireless_endpoints"][:16]}, indent=1).encode())
    return norm


# --------------------------------------------------------------------------- validation

def validate_serial(serial: str) -> str:
    s = str(serial or "").strip()
    if not s or s.startswith("-") or _BAD_SHELL_CHARS.search(s) or not _SERIAL_RE.fullmatch(s):
        raise ValueError(f"Invalid device serial: {serial!r}")
    return s


def validate_resolution(resolution: str) -> str:
    s = str(resolution or "").strip().lower()
    m = _RES_RE.fullmatch(s)
    if not m:
        raise ValueError(f"Invalid resolution {resolution!r}; expected WIDTHxHEIGHT (e.g. 1920x1080).")
    w, h = int(m.group(1)), int(m.group(2))
    if not (320 <= w <= 7680 and 320 <= h <= 4320):
        raise ValueError(f"Resolution {resolution!r} is out of range (320x320 to 7680x4320).")
    return f"{w}x{h}"


def validate_dpi(dpi: int | str) -> int:
    if isinstance(dpi, bool):
        raise ValueError(f"Invalid DPI: {dpi!r}")
    try:
        val = int(dpi)
    except (TypeError, ValueError) as exc:
        raise ValueError(f"Invalid DPI: {dpi!r}") from exc
    if not (72 <= val <= 640):
        raise ValueError(f"DPI {val} is out of range (72 to 640).")
    return val


def sanitize_title(title: str | None, default: str) -> str:
    if title is None:
        return default
    cleaned = re.sub(r"[\x00-\x1f\x7f]+", " ", str(title)).strip()
    cleaned = re.sub(r"\s+", " ", cleaned)[:80]
    return cleaned or default


def sanitize_airplay_name(name: str | None) -> str:
    if name is None or not str(name).strip():
        return DEFAULT_AIRPLAY_NAME
    s = str(name).strip()
    if s.startswith("-") or not _SAFE_NAME_RE.fullmatch(s):
        raise ValueError(f"Invalid AirPlay receiver name: {name!r}")
    return s


def validate_wireless_host(host_port: str, allow_loopback: bool = False) -> str:
    """Validate an ADB wireless target ``host:port``.

    Allows ONLY private/Tailscale IP addresses (RFC 1918, 100.64.0.0/10, link-local,
    IPv6 ULA/link-local) and ``*.ts.net`` hostnames. Refuses public internet targets,
    loopback (unless testing), bad ports, and any shell metacharacters.
    """
    if not isinstance(host_port, str):
        raise ValueError("Wireless ADB target must be a host:port string.")
    raw = host_port.strip()
    if not raw or raw.startswith("-") or _BAD_SHELL_CHARS.search(raw) or any(ord(c) < 32 or ord(c) == 127 for c in raw):
        raise ValueError(f"Invalid wireless ADB target: {host_port!r}")

    is_v6 = False
    if raw.startswith("["):
        end = raw.find("]")
        if end < 0 or end + 1 >= len(raw) or raw[end + 1] != ":":
            raise ValueError(f"Invalid IPv6 host:port target: {host_port!r}")
        host = raw[1:end]
        port_s = raw[end + 2:]
        is_v6 = True
    else:
        if raw.count(":") != 1:
            raise ValueError(f"Wireless ADB target must be host:port (or [ipv6]:port): {host_port!r}")
        host, port_s = raw.split(":", 1)

    if not port_s.isascii() or not port_s.isdigit():
        raise ValueError(f"Invalid port in wireless ADB target: {host_port!r}")
    port = int(port_s)
    if not (1 <= port <= 65535):
        raise ValueError(f"Port out of range (1-65535) in wireless ADB target: {host_port!r}")

    if not host:
        raise ValueError(f"Missing host in wireless ADB target: {host_port!r}")

    try:
        ip = ipaddress.ip_address(host)
    except ValueError:
        if is_v6:
            raise ValueError(f"Invalid IPv6 address in wireless ADB target: {host_port!r}")
        lower = host.lower()
        if not _TS_HOST_RE.fullmatch(lower):
            raise ValueError(
                f"Refusing wireless ADB target {host_port!r}: only private/Tailscale IPs and *.ts.net hostnames are allowed."
            )
        return f"{lower}:{port}"

    if not core.is_private_addr(str(ip), allow_loopback=allow_loopback):
        raise ValueError(
            f"Refusing wireless ADB target {host_port!r}: only private/Tailscale IP ranges are allowed."
        )
    return f"[{ip}]:{port}" if ip.version == 6 else f"{ip}:{port}"


def validate_pairing_code(code: str) -> str:
    s = str(code or "").strip()
    if not _PAIR_CODE_RE.fullmatch(s):
        raise ValueError("Invalid wireless ADB pairing code: expected 4-12 numeric digits.")
    return s


# --------------------------------------------------------------------------- subprocess helpers

def _default_run(argv: list[str], timeout: float = 5.0) -> tuple[int, str, str]:
    try:
        p = subprocess.run(argv, capture_output=True, text=True, timeout=timeout, stdin=subprocess.DEVNULL)
        return p.returncode, p.stdout, p.stderr
    except FileNotFoundError:
        return 127, "", f"{argv[0]}: not found"
    except subprocess.TimeoutExpired:
        return 124, "", f"{argv[0]}: timed out"
    except OSError as exc:
        return 1, "", str(exc)


def _default_spawn(argv: list[str], env: dict[str, str]) -> int:
    proc = subprocess.Popen(
        argv,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        start_new_session=True,
    )
    return proc.pid


def _pid_alive(pid: int) -> bool:
    if not isinstance(pid, int) or pid <= 0:
        return False
    try:
        os.kill(pid, 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    except OSError:
        return False
    try:
        stat = pathlib.Path(f"/proc/{pid}/stat").read_text()
        rparen = stat.rfind(")")
        if rparen >= 0:
            fields = stat[rparen + 2:].split()
            if fields and fields[0] == "Z":
                return False
    except OSError:
        pass
    return True


def _kill_pid(pid: int, is_alive: Callable[[int], bool] = _pid_alive) -> None:
    try:
        os.kill(pid, signal.SIGTERM)
    except ProcessLookupError:
        return
    except OSError:
        return
    deadline = time.monotonic() + 1.0
    while time.monotonic() < deadline:
        if not is_alive(pid):
            return
        time.sleep(0.05)
    try:
        os.kill(pid, signal.SIGKILL)
    except OSError:
        pass


# --------------------------------------------------------------------------- tool & device discovery

def tool_status(which: Which | None = None) -> dict[str, bool]:
    w = which or shutil.which
    scrcpy = bool(w("scrcpy"))
    adb = bool(w("adb"))
    uxplay = bool(w("uxplay"))
    idevice_id = bool(w("idevice_id"))
    ideviceinfo = bool(w("ideviceinfo"))
    return {
        "scrcpy": scrcpy,
        "adb": adb,
        "uxplay": uxplay,
        "idevice_id": idevice_id,
        "ideviceinfo": ideviceinfo,
        "android_ready": scrcpy and adb,
        "ios_ready": uxplay,
    }


def parse_adb_devices(output: str) -> list[dict[str, Any]]:
    """Parse ``adb devices -l`` output into structured Android device records."""
    devices: list[dict[str, Any]] = []
    for raw_line in (output or "").splitlines():
        line = raw_line.strip()
        if not line or line.startswith("*") or line.lower().startswith("list of devices"):
            continue
        parts = line.split()
        if len(parts) < 2:
            continue
        serial, state = parts[0], parts[1]
        if state not in ("device", "unauthorized", "offline", "recovery", "sideload", "authorizing", "no permissions"):
            continue
        meta: dict[str, str] = {}
        for token in parts[2:]:
            if ":" in token:
                k, v = token.split(":", 1)
                meta[k] = v
        model = meta.get("model", "").replace("_", " ").strip()
        product = meta.get("product", "").strip()
        dev_code = meta.get("device", "").strip()
        transport = "usb" if "usb" in meta else ("wireless" if ":" in serial else "usb")
        devices.append({
            "platform": "android",
            "serial": serial,
            "name": model or dev_code or serial,
            "model": model,
            "product": product,
            "transport": transport,
            "state": state,
            "connected": state == "device",
            "saved": False,
            "capabilities": dict(ANDROID_CAPABILITIES),
        })
    return devices


def detect_devices(
    *,
    runner: Runner | None = None,
    which: Which | None = None,
    cfg_path: pathlib.Path | None = None,
) -> list[dict[str, Any]]:
    """Discover USB/wireless Android devices, saved wireless ADB endpoints, and USB iOS devices."""
    run = runner or _default_run
    w = which or shutil.which
    devices: list[dict[str, Any]] = []
    by_serial: dict[str, dict[str, Any]] = {}

    if w("adb"):
        rc, out, _ = run(["adb", "devices", "-l"], 3.0)
        if rc == 0 and out:
            for dev in parse_adb_devices(out):
                devices.append(dev)
                by_serial[dev["serial"]] = dev

    cfg = load_screen_config(cfg_path)
    for ep in cfg.get("wireless_endpoints", []):
        hp = ep["host_port"]
        if hp in by_serial:
            by_serial[hp]["saved"] = True
            if ep.get("name") and by_serial[hp]["name"] == hp:
                by_serial[hp]["name"] = ep["name"]
        else:
            entry = {
                "platform": "android",
                "serial": hp,
                "name": ep.get("name") or hp,
                "model": "",
                "product": "",
                "transport": "wireless",
                "state": "saved",
                "connected": False,
                "saved": True,
                "capabilities": dict(ANDROID_CAPABILITIES),
            }
            devices.append(entry)
            by_serial[hp] = entry

    if w("idevice_id"):
        rc, out, _ = run(["idevice_id", "-l"], 3.0)
        if rc == 0 and out:
            has_info = bool(w("ideviceinfo"))
            seen_udids: set[str] = set()
            for raw_line in out.splitlines():
                udid = raw_line.strip()
                if not udid or udid in seen_udids or not _UDID_RE.fullmatch(udid):
                    continue
                seen_udids.add(udid)
                dev_name = ""
                model = ""
                if has_info:
                    r_n, o_n, _ = run(["ideviceinfo", "-u", udid, "-k", "DeviceName"], 2.0)
                    if r_n == 0 and o_n.strip():
                        dev_name = sanitize_title(o_n.strip(), "")
                    r_m, o_m, _ = run(["ideviceinfo", "-u", udid, "-k", "ProductType"], 2.0)
                    if r_m == 0 and o_m.strip():
                        model = sanitize_title(o_m.strip(), "")
                devices.append({
                    "platform": "ios",
                    "serial": udid,
                    "name": dev_name or model or "iPhone / iPad",
                    "model": model,
                    "product": model,
                    "transport": "usb",
                    "state": "device",
                    "connected": True,
                    "saved": False,
                    "capabilities": dict(IOS_CAPABILITIES),
                })

    return devices


# --------------------------------------------------------------------------- command builders

def build_scrcpy_cmd(
    serial: str | None = None,
    dex: bool = False,
    resolution: str = DEFAULT_RESOLUTION,
    dpi: int = DEFAULT_DPI,
    title: str | None = None,
    stay_awake: bool = True,
    turn_screen_off: bool = False,
    audio: bool = True,
) -> list[str]:
    """Build a safe ``scrcpy`` argv list for Android mirror or DeX virtual desktop mode."""
    argv: list[str] = ["scrcpy"]
    clean_serial = validate_serial(serial) if serial is not None and str(serial).strip() != "" else None
    if clean_serial:
        argv.extend(["-s", clean_serial])

    default_title = "Obuntu Phone DeX" if dex else "Obuntu Phone"
    window_title = sanitize_title(title, default_title)
    argv.append(f"--window-title={window_title}")

    if stay_awake:
        argv.append("--stay-awake")
    if turn_screen_off:
        argv.append("--turn-screen-off")
    if not audio:
        argv.append("--no-audio")
    if dex:
        res = validate_resolution(resolution)
        clean_dpi = validate_dpi(dpi)
        argv.append(f"--new-display={res}/{clean_dpi}")
    return argv


def scrcpy_env(base_env: dict[str, str] | None = None) -> dict[str, str]:
    """Return environment for scrcpy with native Wayland SDL driver when WAYLAND_DISPLAY is set."""
    env = dict(os.environ if base_env is None else base_env)
    if env.get("WAYLAND_DISPLAY"):
        env["SDL_VIDEODRIVER"] = "wayland"
    return env


def build_uxplay_cmd(name: str | None = None, fullscreen: bool = False) -> list[str]:
    """Build a safe ``uxplay`` argv list for iOS AirPlay screen and audio mirroring."""
    receiver = sanitize_airplay_name(name)
    argv = ["uxplay", "-n", receiver]
    if fullscreen:
        argv.append("-fs")
    return argv


def uxplay_env(base_env: dict[str, str] | None = None) -> dict[str, str]:
    """Return environment for uxplay preferring Wayland sinks when WAYLAND_DISPLAY is set."""
    env = dict(os.environ if base_env is None else base_env)
    if env.get("WAYLAND_DISPLAY"):
        env.setdefault("GDK_BACKEND", "wayland")
        env.setdefault("SDL_VIDEODRIVER", "wayland")
    return env


# --------------------------------------------------------------------------- wireless ADB

def pair_wireless_adb(
    host_port: str,
    code: str,
    *,
    runner: Runner | None = None,
    which: Which | None = None,
    allow_loopback: bool = False,
) -> dict[str, Any]:
    """Pair with an Android Wireless Debugging endpoint over a private/Tailscale network."""
    target = validate_wireless_host(host_port, allow_loopback=allow_loopback)
    clean_code = validate_pairing_code(code)
    w = which or shutil.which
    if not w("adb"):
        return {
            "ok": False,
            "host_port": target,
            "error": "adb is not installed. Run: obuntu-phone screen install android",
            "missing_tools": ["adb"],
        }
    run = runner or _default_run
    rc, out, err = run(["adb", "pair", target, clean_code], 20.0)
    combined = (out + "\n" + err).strip()
    low = combined.lower()
    ok = rc == 0 and ("successfully paired" in low or ("failed" not in low and "error" not in low))
    msg = (f"Paired wireless ADB with {target}." if ok
           else (sanitize_title(combined.replace(clean_code, "<redacted>"), "") or f"Failed to pair with {target}."))
    return {"ok": ok, "host_port": target, "message": msg}


def connect_wireless_adb(
    host_port: str,
    *,
    name: str = "",
    runner: Runner | None = None,
    which: Which | None = None,
    cfg_path: pathlib.Path | None = None,
    allow_loopback: bool = False,
) -> dict[str, Any]:
    """Connect to an Android Wireless Debugging endpoint on a private/Tailscale network and save it."""
    target = validate_wireless_host(host_port, allow_loopback=allow_loopback)
    w = which or shutil.which
    if not w("adb"):
        return {
            "ok": False,
            "host_port": target,
            "error": "adb is not installed. Run: obuntu-phone screen install android",
            "missing_tools": ["adb"],
        }
    run = runner or _default_run
    rc, out, err = run(["adb", "connect", target], 15.0)
    combined = (out + "\n" + err).strip()
    low = combined.lower()
    failed = any(bad in low for bad in ("failed to connect", "cannot connect", "unable to connect", "refused", "error:"))
    ok = rc == 0 and not failed and ("connected to" in low or "already connected" in low)
    if ok:
        save_wireless_endpoint(target, name=name, path=cfg_path, allow_loopback=allow_loopback)
    msg = (f"Connected wireless ADB to {target}." if ok
           else (sanitize_title(combined, "") or f"Failed to connect to {target}."))
    return {"ok": ok, "host_port": target, "message": msg}


# --------------------------------------------------------------------------- session lifecycle

def read_session(
    path: pathlib.Path | None = None,
    is_alive: Callable[[int], bool] | None = None,
) -> dict[str, Any] | None:
    """Return the active screen/DeX/AirPlay session from screen.json, clearing stale entries."""
    p = state_path(path)
    try:
        raw = json.loads(p.read_text())
    except (OSError, ValueError):
        return None
    if not isinstance(raw, dict):
        p.unlink(missing_ok=True)
        return None
    pid = raw.get("pid")
    alive_fn = is_alive or _pid_alive
    if not isinstance(pid, int) or isinstance(pid, bool) or not alive_fn(pid):
        p.unlink(missing_ok=True)
        return None
    return {
        "pid": pid,
        "mode": str(raw.get("mode", "")),
        "platform": str(raw.get("platform", "")),
        "serial": str(raw.get("serial", "")),
        "title": str(raw.get("title", "")),
        "resolution": str(raw.get("resolution", "")),
        "dpi": int(raw.get("dpi", 0) or 0),
        "argv": [str(x) for x in (raw.get("argv") or [])],
        "started_at": str(raw.get("started_at", "")),
    }


def _write_session(session: dict[str, Any], path: pathlib.Path | None = None) -> None:
    p = state_path(path)
    with core._Lock(p):
        core.write_private(p, json.dumps(session, indent=1).encode())


def stop(
    *,
    st_path: pathlib.Path | None = None,
    is_alive: Callable[[int], bool] | None = None,
    killer: Callable[[int], None] | None = None,
) -> dict[str, Any]:
    """Stop the active phone screen, DeX, or AirPlay session if running."""
    p = state_path(st_path)
    alive_fn = is_alive or _pid_alive
    session = read_session(path=p, is_alive=alive_fn)
    if session is None:
        p.unlink(missing_ok=True)
        return {"ok": True, "stopped": False, "message": "No active phone screen session."}
    pid = session["pid"]
    if killer is not None:
        killer(pid)
    else:
        _kill_pid(pid, is_alive=alive_fn)
    p.unlink(missing_ok=True)
    return {
        "ok": True,
        "stopped": True,
        "pid": pid,
        "mode": session["mode"],
        "platform": session["platform"],
        "message": f"Stopped phone screen session ({session['mode']}).",
    }


def start_android(
    serial: str | None = None,
    dex: bool = False,
    resolution: str = DEFAULT_RESOLUTION,
    dpi: int = DEFAULT_DPI,
    title: str | None = None,
    stay_awake: bool = True,
    turn_screen_off: bool = False,
    audio: bool = True,
    *,
    spawner: Spawner | None = None,
    which: Which | None = None,
    st_path: pathlib.Path | None = None,
    is_alive: Callable[[int], bool] | None = None,
    killer: Callable[[int], None] | None = None,
    base_env: dict[str, str] | None = None,
) -> dict[str, Any]:
    """Launch Android screen mirroring or DeX desktop mode via scrcpy."""
    argv = build_scrcpy_cmd(
        serial=serial,
        dex=dex,
        resolution=resolution,
        dpi=dpi,
        title=title,
        stay_awake=stay_awake,
        turn_screen_off=turn_screen_off,
        audio=audio,
    )
    w = which or shutil.which
    missing = [t for t in ("scrcpy",) if not w(t)]
    if missing:
        return {
            "ok": False,
            "error": "scrcpy is not installed. Run: obuntu-phone screen install android",
            "missing_tools": missing,
        }

    stop(st_path=st_path, is_alive=is_alive, killer=killer)
    spawn = spawner or _default_spawn
    pid = spawn(argv, scrcpy_env(base_env))
    mode = "dex" if dex else "mirror"
    clean_serial = validate_serial(serial) if serial is not None and str(serial).strip() != "" else ""
    session = {
        "pid": int(pid),
        "mode": mode,
        "platform": "android",
        "serial": clean_serial,
        "title": sanitize_title(title, "Obuntu Phone DeX" if dex else "Obuntu Phone"),
        "resolution": validate_resolution(resolution) if dex else "",
        "dpi": validate_dpi(dpi) if dex else 0,
        "argv": argv,
        "started_at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
    }
    _write_session(session, path=st_path)
    return {
        "ok": True,
        "session": session,
        "capabilities": dict(ANDROID_CAPABILITIES),
        "message": f"Started Android {'DeX desktop' if dex else 'screen mirror'} session.",
    }


def start_ios(
    name: str | None = None,
    fullscreen: bool = False,
    *,
    spawner: Spawner | None = None,
    which: Which | None = None,
    st_path: pathlib.Path | None = None,
    is_alive: Callable[[int], bool] | None = None,
    killer: Callable[[int], None] | None = None,
    base_env: dict[str, str] | None = None,
) -> dict[str, Any]:
    """Launch the uxplay AirPlay receiver to mirror an iPhone or iPad screen into an Obuntu window."""
    receiver = sanitize_airplay_name(name)
    argv = build_uxplay_cmd(name=receiver, fullscreen=fullscreen)
    w = which or shutil.which
    if not w("uxplay"):
        return {
            "ok": False,
            "error": "uxplay is not installed. Run: obuntu-phone screen install ios",
            "missing_tools": ["uxplay"],
        }

    stop(st_path=st_path, is_alive=is_alive, killer=killer)
    spawn = spawner or _default_spawn
    pid = spawn(argv, uxplay_env(base_env))
    session = {
        "pid": int(pid),
        "mode": "ios",
        "platform": "ios",
        "serial": "",
        "title": receiver,
        "resolution": "",
        "dpi": 0,
        "argv": argv,
        "started_at": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
    }
    _write_session(session, path=st_path)
    return {
        "ok": True,
        "session": session,
        "capabilities": dict(IOS_CAPABILITIES),
        "message": (
            f"AirPlay receiver '{receiver}' started. Open Control Center -> Screen Mirroring on your "
            f"iPhone or iPad and choose '{receiver}'."
        ),
    }


def status(
    *,
    runner: Runner | None = None,
    which: Which | None = None,
    cfg_path: pathlib.Path | None = None,
    st_path: pathlib.Path | None = None,
    is_alive: Callable[[int], bool] | None = None,
) -> dict[str, Any]:
    """Return full phone screen status, tool readiness, detected devices, and platform capabilities."""
    tools = tool_status(which=which)
    session = read_session(path=st_path, is_alive=is_alive)
    devices = detect_devices(runner=runner, which=which, cfg_path=cfg_path)
    return {
        "active": session is not None,
        "session": session,
        "tools": tools,
        "devices": devices,
        "capabilities": {
            "android": dict(ANDROID_CAPABILITIES),
            "ios": dict(IOS_CAPABILITIES),
        },
    }


# --------------------------------------------------------------------------- on-demand install

def build_install_cmd(platform: str = "all", euid: int | None = None) -> list[str]:
    """Return the apt-get command (via pkexec when non-root) to install screen mirroring tools on demand."""
    p = str(platform or "all").strip().lower()
    if p == "android":
        pkgs = list(ANDROID_PACKAGES)
    elif p == "ios":
        pkgs = list(IOS_PACKAGES)
    elif p == "all":
        pkgs = list(ANDROID_PACKAGES) + list(IOS_PACKAGES)
    else:
        raise ValueError(f"Unknown platform {platform!r}; expected 'android', 'ios', or 'all'.")
    argv = ["apt-get", "install", "-y", *pkgs]
    uid = os.geteuid() if euid is None else euid
    return argv if uid == 0 else ["pkexec", *argv]


def install_tools(
    platform: str = "all",
    *,
    runner: Runner | None = None,
    euid: int | None = None,
) -> dict[str, Any]:
    """Install Android (scrcpy, adb) and/or iOS (uxplay, libimobiledevice-utils) screen tools on demand."""
    p = str(platform or "all").strip().lower()
    argv = build_install_cmd(p, euid=euid)
    pkgs = list(ANDROID_PACKAGES if p == "android" else IOS_PACKAGES if p == "ios" else ANDROID_PACKAGES + IOS_PACKAGES)
    run = runner or _default_run
    rc, out, err = run(argv, 300.0)
    ok = rc == 0
    detail = sanitize_title((err or out).strip().splitlines()[-1] if (err or out).strip() else "", "")
    return {
        "ok": ok,
        "platform": p,
        "packages": pkgs,
        "argv": argv,
        "returncode": rc,
        "message": (f"Installed {', '.join(pkgs)}." if ok else (detail or f"Failed to install {', '.join(pkgs)}.")),
    }
