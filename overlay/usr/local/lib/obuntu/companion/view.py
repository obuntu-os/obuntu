#!/usr/bin/env python3
"""See, and if allowed use, this computer's screen from a paired phone.

What makes it safe:
  * off until it is turned on for a phone: "watch" or "control" (`obuntu-phone view`), and an organisation policy can forbid it
  * the phone's pairing signs every request; on top of TLS, video and input are encrypted with keys made for this session
    alone from P-256 and ML-KEM-768 together (both sides' halves are thrown away afterwards). No ML-KEM, no session: there
    is no weaker fallback
  * private windows (chat, mail, password managers) and Obuntu's own password cards are left out by Hyprland itself before
    the picture is captured: they are black on the phone. The rule is in force before the first frame
  * it ends when the screen locks, and never types into the lock screen
  * the top bar says who is watching for as long as it lasts, with Stop

The picture is H.264 straight from the graphics chip (wf-recorder, wlr-screencopy), one record per frame, sent the moment it
is ready. Nothing is ever written to disk.
"""
from __future__ import annotations

import collections
import fcntl
import json
import os
import pathlib
import re
import secrets
import select
import shutil
import struct
import subprocess
import threading
import time
from typing import Any, Callable, Iterator

from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.asymmetric import ec
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.kdf.hkdf import HKDF

from companion import core

MODES = ("off", "watch", "control")
INFO = b"obuntu-phone/view/v1|"
# Record types, phone-bound. Every record: u32 length | AES-256-GCM(type byte + payload), nonce = a counter
T_INFO, T_KEY, T_DELTA, T_END, T_PING = 0, 1, 2, 3, 4
MAX_INPUT = 4096
QUEUE_BYTES = 3_000_000        # more than this waiting, or a picture waiting this long, = the connection is too slow for this quality
QUEUE_SECONDS = 1.2
ASK_SECONDS, ASK_AGAIN = 120, 60
START_TIMEOUT = 15.0           # the phone must open the stream this soon after starting
UNIT = "obuntu-phone-view"
SHARP, BALANCED, SAVER = "sharp", "balanced", "saver"
STEP_DOWN = {SHARP: BALANCED, BALANCED: SAVER, SAVER: SAVER}
# quality: (longest side in pixels, constant quality for VA-API / NVENC, for x264, frames a second)
QUALITY = {SHARP: (0, 25, 23, 30), BALANCED: (1280, 27, 26, 30), SAVER: (960, 32, 31, 20)}


# --------------------------------------------------------------------------- keys and records
def session_keys(ss_ecdh: bytes, ss_kem: bytes, transcript: bytes, session: str) -> tuple[bytes, bytes]:
    """(video key, input key) for one session: secret as long as either P-256 or ML-KEM-768 holds."""
    import hashlib
    k = HKDF(algorithm=hashes.SHA256(), length=64, salt=hashlib.sha256(transcript).digest(), info=INFO + session.encode()).derive(ss_ecdh + ss_kem)
    return k[:32], k[32:]


def agree(phone_ec: bytes, phone_kem: bytes, session: str) -> tuple[dict[str, str], bytes, bytes]:
    """The computer's half: (what to answer, video key, input key). Raises ValueError for malformed keys."""
    from companion import mlkem
    try:
        mine = ec.generate_private_key(ec.SECP256R1())
        my_pub = core.pub_raw(mine)
        ss_e = mine.exchange(ec.ECDH(), core.pub_from_raw(phone_ec))
        ct, ss_k = mlkem.encapsulate(phone_kem)
    except mlkem.Unavailable:
        raise
    except Exception as e:
        raise ValueError("bad key") from e
    down, up = session_keys(ss_e, ss_k, phone_ec + phone_kem + my_pub + ct, session)
    return {"ec": core.b64u(my_pub), "ct": core.b64u(ct)}, down, up


class Sealer:
    """Numbered records: one can't be dropped, repeated or reordered without the other side noticing."""

    def __init__(self, key: bytes, session: str) -> None:
        self._aead, self._aad, self._n = AESGCM(key), session.encode(), 0

    def _nonce(self) -> bytes:
        n = self._n.to_bytes(12, "big")
        self._n += 1
        return n

    def seal(self, kind: int, payload: bytes) -> bytes:
        ct = self._aead.encrypt(self._nonce(), bytes([kind]) + payload, self._aad)
        return struct.pack(">I", len(ct)) + ct

    def open(self, ct: bytes) -> tuple[int, bytes]:
        p = self._aead.decrypt(self._nonce(), ct, self._aad)
        return p[0], p[1:]


# --------------------------------------------------------------------------- H.264: one record per picture
class Frames:
    """Cuts a raw H.264 stream into whole pictures. A picture ends where the next begins; flush() takes one that is complete
    because the encoder went quiet (a still screen sends nothing more)."""

    def __init__(self) -> None:
        self._buf = bytearray()
        self._scan = 0
        self._has_slice = False
        self._key = False

    def feed(self, data: bytes) -> list[tuple[bool, bytes]]:
        out = []
        self._buf += data
        while True:
            i = self._buf.find(b"\0\0\1", self._scan)
            if i < 0 or i + 4 >= len(self._buf):
                self._scan = max(self._scan, len(self._buf) - 4) if i < 0 else i
                return out
            t = self._buf[i + 3] & 31
            begins = t in (6, 7, 9) or (t in (1, 5) and self._buf[i + 4] & 0x80)      # first_mb_in_slice == 0
            if begins and self._has_slice:
                cut = i - 1 if i > 0 and self._buf[i - 1] == 0 else i
                out.append((self._key, bytes(self._buf[:cut])))
                del self._buf[:cut]
                self._scan, self._has_slice, self._key = 0, False, False
                continue
            if t in (1, 5):
                self._has_slice = True
                self._key = self._key or t == 5
            self._scan = i + 3

    def flush(self) -> tuple[bool, bytes] | None:
        if not self._has_slice:
            return None
        f = (self._key, bytes(self._buf))
        self._buf.clear()
        self._scan, self._has_slice, self._key = 0, False, False
        return f


# --------------------------------------------------------------------------- what is on screen
def focused_monitor() -> dict[str, Any] | None:
    from computer.hypr_ipc import hypr_request
    mons = hypr_request("monitors")
    mons = [m for m in mons if isinstance(m, dict) and not m.get("disabled")] if isinstance(mons, list) else []
    return next((m for m in mons if m.get("focused")), mons[0] if mons else None)


def picture_size(mon: dict[str, Any], quality: str) -> tuple[int, int]:
    """Even numbers, never larger than the screen."""
    w, h = int(mon["width"]), int(mon["height"])
    side = QUALITY[quality][0]
    if side and max(w, h) > side:
        w, h = (side, round(h * side / w)) if w >= h else (round(w * side / h), side)
    return w // 2 * 2, h // 2 * 2


def _render_vendor(dev: pathlib.Path) -> str:
    try:
        return (pathlib.Path("/sys/class/drm") / dev.name / "device/vendor").read_text().strip().lower()
    except OSError:
        return ""


def encoders() -> list[tuple[str, str]]:
    """(codec, device) to try, best first: the graphics chip, then the processor."""
    # NVIDIA DRM nodes (0x10de) have no VA-API driver; skip them so probing does not stall or touch the wrong GPU.
    out = [("h264_vaapi", str(d)) for d in sorted(pathlib.Path("/dev/dri").glob("renderD*")) if _render_vendor(d) != "0x10de"]
    if pathlib.Path("/dev/nvidiactl").exists():
        out.append(("h264_nvenc", ""))
    return out + [("libx264", "")]


def capture_argv(mon: dict[str, Any], quality: str, enc: tuple[str, str]) -> list[str]:
    codec, dev = enc
    _side, qp, crf, fps = QUALITY[quality]
    w, h = picture_size(mon, quality)
    scaled = (w, h) != (int(mon["width"]), int(mon["height"]))
    # -D (--no-damage) + bounded framerate guarantees frame 0 arrives immediately even on a still desktop,
    # never misses subtle compositor updates, and delivers a fresh keyframe every 2s (g=fps*2) for fast recovery.
    a = ["wf-recorder", "-y", "-D", "-r", str(fps), "-o", str(mon["name"]), "-m", "h264", "-c", codec, "-b", "0", "-p", "g=%d" % (fps * 2)]
    if codec == "h264_vaapi":
        a += ["-d", dev, "-p", "qp=%d" % qp, "-p", "async_depth=1"]
        if scaled:
            a += ["-F", "scale_vaapi=w=%d:h=%d:format=nv12:out_range=full" % (w, h)]
    else:
        if codec == "h264_nvenc":
            a += ["-p", "preset=p1", "-p", "tune=ull", "-p", "rc=constqp", "-p", "qp=%d" % qp]
        else:
            a += ["-p", "preset=ultrafast", "-p", "tune=zerolatency", "-p", "crf=%d" % crf, "-p", "x264-params=sliced-threads=0"]
        a += ["-x", "yuv420p"]
        if scaled:
            a += ["-F", "scale=%d:%d" % (w, h)]
    return a


def in_unit(argv: list[str]) -> list[str]:
    """The capture runs in its own unit: outside the phone service's small memory limit, and gone the moment that service is.
    wf-recorder prints its log to standard output, so the video gets a descriptor of its own (3), which is our pipe."""
    env = [f"--setenv={k}={os.environ[k]}" for k in ("WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "LIBVA_DRIVER_NAME") if os.environ.get(k)]
    # wf-recorder exits cleanly on SIGINT (not SIGTERM when compositor-stalled); short TimeoutStopSec + SuccessExitStatus
    # prevents 90s stop timeouts and spurious failed-unit alerts if the session ends or the compositor restarts.
    return ["systemd-run", "--user", "--quiet", "--collect", "--pipe", "--wait", "--service-type=exec", "--unit=%s-%s" % (UNIT, secrets.token_hex(4)),
            "--description=Obuntu: this screen on your phone", "-p", "BindsTo=obuntu-phone.service", "-p", "MemoryMax=1G",
            "-p", "KillSignal=SIGINT", "-p", "TimeoutStopSec=3s", "-p", "SuccessExitStatus=SIGINT SIGTERM SIGPIPE 130 141 143", *env, "--",
            "sh", "-c", 'exec 3>&1 1>/dev/null 2>&1; exec "$@" -f /dev/fd/3', "sh", *argv]


class Capture:
    """One running capture: read(timeout) -> bytes, b"" at the end, None when nothing came."""

    def __init__(self, argv: list[str], wrap: Callable[[list[str]], list[str]] = in_unit) -> None:
        r, w = os.pipe()
        try:
            fcntl.fcntl(w, 1031, 1 << 20)          # F_SETPIPE_SZ: a whole key frame fits, so it arrives in one go
        except OSError:
            pass
        self._r = r
        self._closed = False
        cmd = wrap(argv)
        self.unit = next((a.split("=", 1)[1] for a in cmd if a.startswith("--unit=")), "")
        self.p = subprocess.Popen(cmd, stdin=subprocess.DEVNULL, stdout=w, stderr=subprocess.DEVNULL)
        os.close(w)

    def read(self, timeout: float) -> bytes | None:
        if self._closed or not select.select([self._r], [], [], timeout)[0]:
            return b"" if self._closed else None
        return os.read(self._r, 1 << 20)

    def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        self.p.terminate()                         # systemd-run client stops; also stop the transient unit explicitly below
        os.close(self._r)
        if self.unit:
            try:
                subprocess.run(["systemctl", "--user", "stop", "--no-block", self.unit],
                               stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=3)
            except (OSError, subprocess.SubprocessError):
                pass
        try:
            self.p.wait(3)
        except subprocess.TimeoutExpired:
            self.p.kill()


_good_encoder: tuple[str, str] | None = None


def open_capture(mon: dict[str, Any], quality: str, start: Callable[[list[str]], Any] = Capture,
                 choices: Callable[[], list[tuple[str, str]]] = encoders) -> tuple[Any, bytes]:
    """Starts the first encoder that really delivers a picture; remembers it. -> (capture, first bytes)"""
    global _good_encoder
    order = choices()
    if _good_encoder in order:
        order = [_good_encoder] + [e for e in order if e != _good_encoder]
    for enc in order:
        cap = start(capture_argv(mon, quality, enc))
        first = cap.read(4.0)
        if first:
            _good_encoder = enc
            return cap, first
        cap.close()
    raise RuntimeError("no picture")


# --------------------------------------------------------------------------- private windows stay on the computer
HIDE = "obuntuphoneview"
PRIVATE_LAYERS = r"^(notifications|obuntu-(polkit|clipboard|form|secret|dialog|prompt|share-picker|computer-hud).*)$"


def _re2(rx: re.Pattern[str]) -> str:
    """A cloud_guard pattern for Hyprland's regex engine (RE2: no look-around)."""
    from computer import cloud_guard as cg
    return rx.pattern.replace(cg._B0, "(?:^|[^a-z0-9])").replace(cg._B1, "(?:[^a-z0-9]|$)")


def private_patterns() -> tuple[str, str]:
    """(class, title) patterns of the windows a phone never sees: all built-in private/chat/mail rules plus any
    organisation/user extras (never weakened by cloud-screenshot unblock exceptions)."""
    from computer import cloud_guard as cg
    try:
        from ai import providers as ap
        policy = ap.load_full_policy()
    except Exception:
        policy = {}
    bl = cg.load_blocklist(policy)
    extra = [re.sub(r"([^A-Za-z0-9 ])", r"\\\1", n) for n in bl.org_extra + bl.user_extra]
    return (r"(?i).*(?:%s).*" % "|".join([_re2(rx) for _l, _c, rx in cg.BUILTIN] + extra),
            r"(?i).*(?:%s).*" % "|".join([_re2(rx) for _l, _c, rx in cg._TITLE_RE] + extra))


def _hyprctl(*args: str) -> bool:
    try:
        r = subprocess.run(["hyprctl", *args], capture_output=True, text=True, timeout=4)
        return r.returncode == 0 and r.stdout.strip() == "ok"
    except (OSError, subprocess.SubprocessError):
        return False


def hide_private(on: bool, ctl: Callable[..., bool] = _hyprctl) -> bool:
    """Hyprland leaves these windows black in any capture while `on`. False when it did not take the rules."""
    if not on:
        return all([ctl("keyword", f"{kind}[{HIDE}{n}]:enable", "false") for kind, n in (("windowrule", "class"), ("windowrule", "title"), ("layerrule", "layer"))])
    cls, title = private_patterns()
    ok = True
    for kind, n, prop, rx in (("windowrule", "class", "match:class", cls), ("windowrule", "title", "match:title", title),
                              ("layerrule", "layer", "match:namespace", PRIVATE_LAYERS)):
        ok = ctl("keyword", f"{kind}[{HIDE}{n}]:{prop}", rx) and ctl("keyword", f"{kind}[{HIDE}{n}]:no_screen_share", "on") \
            and ctl("keyword", f"{kind}[{HIDE}{n}]:enable", "true") and ok
    return ok


class ReloadWatch:
    """Reloading Hyprland's settings (a new theme, an update) drops the rules above. hit() says so before a frame is sent."""

    def __init__(self) -> None:
        import socket
        from computer.hypr_ipc import socket_path
        self._s = None
        path = socket_path(".socket2.sock")
        if path:
            s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                s.connect(path)
                s.setblocking(False)
                self._s = s
            except OSError:
                s.close()

    def ok(self) -> bool:
        return self._s is not None

    def hit(self) -> bool:
        seen = b""
        try:
            while self._s is not None:
                d = self._s.recv(65536)
                if not d:
                    return True                      # Hyprland is gone or restarting
                seen = seen[-20:] + d
                if b"configreloaded" in seen:
                    return True
        except BlockingIOError:
            pass
        except OSError:
            return True
        return False

    def close(self) -> None:
        if self._s is not None:
            self._s.close()


# --------------------------------------------------------------------------- input from the phone
KEYS = {"Escape", "Return", "Tab", "BackSpace", "Delete", "Up", "Down", "Left", "Right", "Home", "End", "Page_Up", "Page_Down", "space"}
MODS = ("ctrl", "alt", "shift")
ACTIONS = {"apps": ("exec", "obuntu-menu"), "overview": ("exec", "obuntu-expose toggle"), "close": ("killactive", ""),
           "next": ("workspace", "e+1"), "previous": ("workspace", "e-1")}


class Hands:
    """Moves, clicks, scrolls and types for the phone. Never on the lock screen."""

    def __init__(self, mon: dict[str, Any], locked: Callable[[], bool] = core.screen_locked) -> None:
        s = float(mon.get("scale") or 1) or 1.0
        turned = int(mon.get("transform") or 0) % 2 == 1
        w, h = int(mon["width"]) / s, int(mon["height"]) / s
        self._x, self._y = int(mon.get("x") or 0), int(mon.get("y") or 0)
        self._w, self._h = (h, w) if turned else (w, h)
        self._locked = locked
        self._ptr: Any = None

    def _pointer(self) -> Any:
        if self._ptr is None:
            from computer.wl_pointer import WaylandVirtualPointer
            p = WaylandVirtualPointer()
            if not p.connect():
                raise OSError("no pointer")
            self._ptr = p
        return self._ptr

    def _move(self, e: dict[str, Any]) -> None:
        from computer.hypr_ipc import hypr_dispatch
        x = self._x + min(max(float(e["x"]), 0.0), 1.0) * (self._w - 1)
        y = self._y + min(max(float(e["y"]), 0.0), 1.0) * (self._h - 1)
        hypr_dispatch("movecursor %d %d" % (x, y))

    def _wtype(self, args: list[str], chars: int = 1) -> None:
        from computer.actuator import agent_typing       # wtype's first key looks like Escape to Hyprland: don't let it stop things
        with agent_typing(chars):
            subprocess.run(["wtype", *args], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=6)

    def do(self, e: dict[str, Any]) -> None:
        if self._locked():
            return
        t = e.get("t")
        if t in ("move", "click", "down", "up") and "x" in e:
            self._move(e)
        if t == "click":
            b = str(e.get("b", "left"))
            if b in ("left", "right", "middle"):
                for _ in range(2 if e.get("n") == 2 else 1):
                    self._pointer().button(b, True)
                    self._pointer().button(b, False)
        elif t in ("down", "up"):
            self._pointer().button("left", t == "down")
        elif t == "scroll":
            self._pointer().scroll(max(-20, min(20, int(e.get("y", 0)))), max(-20, min(20, int(e.get("x2", 0)))))
        elif t == "text":
            s = "".join(c for c in str(e.get("s", ""))[:500] if c.isprintable())
            if s:
                self._wtype(["--", s], len(s))
        elif t == "key":
            k, mods = str(e.get("k", "")), [m for m in MODS if m in (e.get("m") or [])]
            if k in KEYS or (len(k) == 1 and k.isprintable() and mods):
                self._wtype([a for m in mods for a in ("-M", m)] + ["-k", k] + [a for m in reversed(mods) for a in ("-m", m)])
        elif t == "action" and e.get("a") in ACTIONS:
            from computer.hypr_ipc import hypr_dispatch
            hypr_dispatch(" ".join(ACTIONS[e["a"]]).strip())

    def close(self) -> None:
        if self._ptr is not None:
            try:
                self._ptr.release_all()                  # a dropped connection must not leave a button held down
                self._ptr.close()
            except OSError:
                pass
            self._ptr = None


# --------------------------------------------------------------------------- one session
def state_path() -> pathlib.Path:
    return core.run_dir() / "view.json"


class Session:
    def __init__(self, dev: dict[str, Any], control: bool, quality: str, auto: bool, mon: dict[str, Any], sid: str, down: bytes, up: bytes,
                 hands: Any) -> None:
        self.id, self.device, self.name = sid, dev["id"], dev["name"]
        self.control, self.quality, self.auto, self.mon = control, quality, auto, mon
        self.down, self.up = Sealer(down, sid), Sealer(up, sid)
        self.hands = hands
        self.started = time.monotonic()
        self.streaming = False
        self.typing = False
        self.reason = ""
        self.ended = threading.Event()

    def end(self, reason: str) -> None:
        if not self.ended.is_set():
            self.reason = reason
            self.ended.set()


class Viewer:
    """The server's side: at most one phone watches at a time."""

    def __init__(self, *, allowed: Callable[[str], str], locked: Callable[[], bool] = core.screen_locked,
                 notify: Callable[[str, str], None] = lambda t, b: None, monitor: Callable[[], dict | None] = focused_monitor,
                 opener: Callable[[dict, str], tuple[Any, bytes]] = open_capture, hide: Callable[[bool], bool] = hide_private,
                 hands: Callable[[dict], Any] = Hands, state: pathlib.Path | None = None,
                 watch: Callable[[], Any] = ReloadWatch) -> None:
        self._allowed, self._locked, self._notify, self._monitor = allowed, locked, notify, monitor
        self._open, self._hide, self._hands = opener, hide, hands
        self._state = state
        self._watch = watch
        self._lock = threading.Lock()
        self.session: Session | None = None

    def _state_file(self) -> pathlib.Path:
        return self._state or state_path()

    # ---- start (a signed request like any other)
    def start(self, req: dict[str, Any], dev: dict[str, Any]) -> tuple[int, dict[str, Any]]:
        mode = self._allowed(dev["id"])
        if mode not in ("watch", "control"):
            return 403, {"error": "off", "message": "Turn on \"See this screen\" for this phone on the computer first."}
        if self._locked():
            return 409, {"error": "locked", "message": "The computer is locked. Unlock it to see its screen."}
        if not shutil.which("wf-recorder"):
            return 503, {"error": "missing", "message": "The computer needs wf-recorder: sudo apt install wf-recorder"}
        with self._lock:
            cur = self.session
            if cur and not cur.ended.is_set() and not cur.streaming and time.monotonic() - cur.started > START_TIMEOUT:
                cur.end("expired")
            if cur and not cur.ended.is_set():
                if cur.device != dev["id"]:
                    return 409, {"error": "busy", "message": "Another phone is watching this computer."}
                cur.end("replaced")
            mon = self._monitor()
            if not mon:
                return 503, {"error": "screen", "message": "The computer's screen could not be found."}
            quality = str(req.get("quality", "auto"))
            sid = secrets.token_hex(12)
            try:
                answer, down, up = agree(core.unb64u(str(req.get("ec", ""))), core.unb64u(str(req.get("kem", ""))), sid)
            except ValueError:
                return 400, {"error": "bad request"}
            except Exception:
                return 503, {"error": "pq", "message": "This computer cannot do post-quantum encryption yet. Update Obuntu."}
            control = mode == "control"
            self.session = Session(dev, control, quality if quality in QUALITY else SHARP, quality not in QUALITY, mon, sid, down, up,
                                   self._hands(mon) if control else None)
        return 200, {**answer, "session": sid, "control": control}

    def _find(self, sid: str, device: str) -> Session | None:
        s = self.session
        return s if s and s.id == sid and s.device == device and not s.ended.is_set() else None

    # ---- video
    def stream(self, sid: str, device: str) -> Iterator[bytes] | None:
        s = self._find(sid, device)
        if not s or s.streaming or time.monotonic() - s.started > START_TIMEOUT:
            return None
        s.streaming = True
        return self._run(s)

    def _shown(self, s: Session, on: bool) -> None:
        p = self._state_file()
        try:
            if on:
                core.write_private(p, json.dumps({"id": s.id, "name": s.name, "control": s.control, "since": int(time.time())}).encode())
            elif json.loads(p.read_text()).get("id") == s.id:
                p.unlink()
        except (OSError, ValueError):
            pass

    def _still(self, s: Session) -> str:
        """Why it has to stop now ("" = carry on)."""
        if s.ended.is_set():
            return s.reason
        mode = self._allowed(s.device)
        if mode not in ("watch", "control") or (s.control and mode != "control"):
            return "off"
        if self._locked():
            return "locked"
        if not self._state_file().exists():      # Stop on the computer removes it
            return "stopped"
        return ""

    def _run(self, s: Session) -> Iterator[bytes]:
        cap = None
        reader = None
        watch = self._watch()                    # before hiding, so a reload in between is noticed
        try:
            if not watch.ok() or not self._hide(True):             # never a frame before the private windows are hidden
                yield s.down.seal(T_END, b'{"reason":"privacy"}')
                return
            self._shown(s, True)
            self._notify("Your screen is on %s" % s.name, "It can %s this computer. Stop it from the top bar." % ("see and use" if s.control else "see"))
            why = ""
            while not why:
                try:
                    cap, first = self._open(s.mon, s.quality)
                except Exception:
                    yield s.down.seal(T_END, b'{"reason":"screen"}')
                    return
                w, h = picture_size(s.mon, s.quality)
                yield s.down.seal(T_INFO, json.dumps({"w": w, "h": h, "quality": s.quality, "control": s.control}).encode())
                reader = _Reader(cap, first)
                last_sent = last_check = time.monotonic()
                slow = reloaded = False
                while not slow and not reloaded:
                    got = reader.get(0.25)
                    now = time.monotonic()
                    if got:
                        for key, pic in got:
                            if watch.hit():
                                reloaded = True      # these pictures may show a private window: drop them, hide again, start afresh
                                break
                            yield s.down.seal(T_KEY if key else T_DELTA, pic)
                        last_sent = time.monotonic()
                        slow = reader.behind()
                    elif now - last_sent > 4:
                        yield s.down.seal(T_PING, b"")       # a still screen sends nothing: this notices a phone that is gone
                        last_sent = now
                    if now - last_check > 0.4:
                        last_check = now
                        why = self._still(s)
                        if why:
                            break
                    if reader.over():                        # a monitor was unplugged or changed: start again on the one in use
                        s.mon = self._monitor() or s.mon
                        if s.hands is not None:
                            s.hands.close()
                            s.hands = self._hands(s.mon)
                        break
                if why:
                    break                                    # tell the phone first, then clear up: stopping the recorder takes seconds
                reader.stop()
                cap = None
                if reloaded or watch.hit():
                    watch.close()
                    time.sleep(0.2)
                    watch = self._watch()
                    if not watch.ok() or not self._hide(True):
                        why = "privacy"
                if slow and s.auto:
                    s.quality = STEP_DOWN[s.quality]         # starts afresh with a whole picture, smaller
            yield s.down.seal(T_END, json.dumps({"reason": why}).encode())
        finally:
            s.end(s.reason or "closed")
            watch.close()
            if reader is not None:
                reader.stop()
            elif cap is not None:
                cap.close()
            if s.hands is not None:
                s.hands.close()
            self._shown(s, False)
            with self._lock:
                others = self.session is not s and self.session is not None and not self.session.ended.is_set()
            if not others:
                self._hide(False)

    # ---- input
    def input_session(self, sid: str, device: str) -> Session | None:
        s = self._find(sid, device)
        if not s or not s.control or s.hands is None or s.typing:
            return None
        s.typing = True
        return s

    def feed(self, s: Session, record: bytes) -> bool:
        """One encrypted record from the phone. False = stop reading (tampered with, or over)."""
        if s.ended.is_set() or not s.streaming:
            return False
        why = self._still(s)
        if why:
            s.end(why)
            return False
        try:
            kind, payload = s.up.open(record)
        except Exception:
            s.end("tampered")
            return False
        if kind != 0:
            return True                                      # a sign of life
        try:
            e = json.loads(payload)
            if isinstance(e, dict) and s.hands is not None:
                s.hands.do(e)
        except (ValueError, KeyError, TypeError, OSError, subprocess.SubprocessError):
            pass
        return True


# --------------------------------------------------------------------------- asking from the phone
def ask_form(name: str) -> str:
    """The card on this computer: "control", "watch" or "" (No, closed, or nobody answered in two minutes)."""
    from companion.insight import in_own_unit
    spec = {"title": "Show this screen on %s?" % name, "icon": "\U000f0132", "danger": True,
            "text": "The phone \"%s\" is asking. Only say yes if you just asked for this on your phone.\n\nChat, mail and password windows stay "
                    "black there. The top bar shows when someone is watching, with Stop. You can turn it off again in Phone companion." % name,
            "ok": "See and use it", "cancel": "No", "buttons": [{"id": "watch", "label": "Only see it", "kind": "ghost"}]}
    rc, out = in_own_unit(["obuntu-form", json.dumps(spec)], timeout=ASK_SECONDS)
    try:
        r = json.loads(out.strip().splitlines()[-1]) if rc == 0 else {}
    except (ValueError, IndexError):
        r = {}
    return "" if not r.get("ok") else "watch" if r.get("button") == "watch" else "control" if r.get("button") == "ok" else ""


class Asker:
    """A phone may ask to see this screen; only a person at this computer can say yes. One card at a time, and after a No (or no
    answer) that phone has to wait before it can ask again."""

    def __init__(self, grant: Callable[[str, str], Any], *, form: Callable[[str], str] = ask_form, mono: Callable[[], float] = time.monotonic,
                 thread: Callable[[Callable[[], None]], None] | None = None) -> None:
        self._grant, self._form, self._mono = grant, form, mono
        self._thread = thread or (lambda fn: threading.Thread(target=fn, daemon=True).start())
        self._lock = threading.Lock()
        self._asking = ""
        self._refused: dict[str, float] = {}

    def state(self, device: str) -> str:
        with self._lock:
            if self._asking == device:
                return "waiting"
            return "refused" if self._mono() < self._refused.get(device, 0) else ""

    def ask(self, dev: dict[str, Any]) -> tuple[int, dict[str, Any]]:
        did = dev["id"]
        with self._lock:
            if self._asking:
                return (200, {"ok": True}) if self._asking == did else (409, {"error": "busy", "message": "Another phone is asking right now."})
            if self._mono() < self._refused.get(did, 0):
                return 429, {"error": "refused", "message": "The answer was no. Wait a minute, or turn it on in Phone companion on the computer."}
            self._asking = did

        def work() -> None:
            mode = ""
            try:
                mode = self._form(str(dev["name"]))
                if mode in ("watch", "control"):
                    self._grant(mode, did)
            finally:
                with self._lock:
                    self._asking = ""
                    if mode not in ("watch", "control"):
                        self._refused[did] = self._mono() + ASK_AGAIN
        self._thread(work)
        return 200, {"ok": True}


class _Reader:
    """Takes pictures off the encoder as fast as it makes them, so a slow phone shows up as a queue and not as a stalled screen."""

    def __init__(self, cap: Any, first: bytes) -> None:
        self._cap, self._frames = cap, Frames()
        self._q: collections.deque[tuple[bool, bytes]] = collections.deque(self._frames.feed(first))
        self._bytes = sum(len(p) for _k, p in self._q)
        self._since = time.monotonic()                   # when the oldest waiting picture came
        self._late = False
        self._cv = threading.Condition()
        self._over = False
        self._stop = False
        self._t = threading.Thread(target=self._loop, daemon=True)
        self._t.start()

    def _put(self, pics: list[tuple[bool, bytes]]) -> None:
        if pics:
            with self._cv:
                if not self._q:
                    self._since = time.monotonic()
                self._q.extend(pics)
                self._bytes += sum(len(p) for _k, p in pics)
                self._cv.notify()

    def _loop(self) -> None:
        try:
            while not self._stop:
                d = self._cap.read(0.006)
                if d is None:
                    f = self._frames.flush()
                    if f:
                        self._put([f])
                    else:
                        d = self._cap.read(0.25)
                if d == b"":
                    break
                if d:
                    self._put(self._frames.feed(d))
        except (OSError, ValueError):
            pass
        with self._cv:
            self._over = True
            self._cv.notify()

    def get(self, timeout: float) -> list[tuple[bool, bytes]]:
        with self._cv:
            if not self._q and not self._over:
                self._cv.wait(timeout)
            out = list(self._q)
            self._late = bool(out) and time.monotonic() - self._since > QUEUE_SECONDS
            self._q.clear()
            self._bytes = 0
            return out

    def behind(self) -> bool:
        with self._cv:
            return self._late or self._bytes > QUEUE_BYTES

    def over(self) -> bool:
        with self._cv:
            return self._over and not self._q

    def stop(self) -> None:
        self._stop = True
        self._cap.close()
        self._t.join(2)
