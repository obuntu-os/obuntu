"""
obuntu-agentd: the optional Obuntu agent layer's live desktop model (per-user, OFF by default).

One small process per user that keeps a cached, event-refreshed model of the desktop so agents
stop re-walking the whole accessibility tree on every step:

  spatial layer   Hyprland socket2 events (open/close/move/focus/workspace/title) keep the window
                  and monitor list current; geometry is re-read cheaply (one j/clients) when stale.
  semantic layer  AT-SPI2 events (children-changed, state-changed, focus, text-changed) mark the
                  focused window's element cache dirty; it is re-walked in the background (throttled,
                  PSI-aware) with the same walker Pilot uses (Rust waypilot-core, Python fallback).
  stitching       elements are cached window-relative and stitched to global coordinates with the
                  window's current origin, so moving a window never needs a new walk.

Served as JSON lines on $XDG_RUNTIME_DIR/obuntu/agentd.sock (0600, same uid checked with
SO_PEERCRED) and, inside VMs only, optionally on AF_VSOCK (host CID only, names redacted).
No TCP. Nothing is written to disk; logs carry counts and timings, never titles or element text.

Requests: {"id": any, "method": M, "params": {...}}  ->  {"id": any, "ok": bool, ...}
  ping | status | snapshot | elements | act | wait_for
"""
from __future__ import annotations

import argparse
import collections
import dataclasses
import functools
import json
import os
import pathlib
import re
import socket
import struct
import subprocess
import sys
import time
from typing import Any, Callable

from . import ABORT_FLAG_PATH, PAUSE_FLAG_PATH, Rect, UIElement
from .perception import compact_active, compact_client, compact_monitors

PROTO = 1
MAX_LINE = 1 << 20
MAX_CLIENTS = 16
MAX_WAIT_S = 60.0
HIDDEN = "[hidden]"
VMADDR_CID_ANY = 0xFFFFFFFF
VMADDR_CID_HOST = 2
DEFAULT_VSOCK_PORT = 7351

# Hyprland dispatchers an agent may run through `act`. No exec/pass/sendshortcut/global/exit/kill:
# the layer moves focus and windows, it never runs programs or injects keys.
ALLOWED_DISPATCHERS = frozenset({
    "focuswindow", "workspace", "movetoworkspace", "movetoworkspacesilent", "togglefloating",
    "fullscreen", "focusmonitor", "movefocus", "cyclenext", "swapnext", "centerwindow", "pin",
    "resizeactive", "moveactive", "togglespecialworkspace",
})
DISPATCH_ARG_RE = re.compile(r"^[A-Za-z0-9_:.,+\- ]{0,120}$")

# socket2 events that change the window/monitor/workspace layout: re-read j/clients (debounced)
HYPR_REFRESH_EVENTS = frozenset({
    "openwindow", "closewindow", "movewindow", "movewindowv2", "changefloatingmode", "fullscreen",
    "workspace", "workspacev2", "focusedmon", "focusedmonv2", "monitoradded", "monitoraddedv2",
    "monitorremoved", "monitorremovedv2", "activespecial", "activespecialv2", "moveworkspace",
    "moveworkspacev2", "createworkspacev2", "destroyworkspacev2", "configreloaded", "pin",
    "minimized", "togglegroup", "moveintogroup", "moveoutofgroup",
})
# socket2 events after which the screen's pixels are still animating (Hyprland fades a closing
# layer out for ~300 ms after `hyprctl layers` stops listing it). Pixel readers (OCR, SoM) wait
# for the picture to settle using `settled_ms` in snapshots.
VISUAL_EVENTS = HYPR_REFRESH_EVENTS | frozenset({
    "openlayer", "closelayer", "activewindow", "activewindowv2", "changefloatingmode", "fullscreen",
})
ATSPI_EVENTS = (
    "object:children-changed",
    "object:state-changed",
    "focus:",
    "object:text-changed",
    "object:property-change:accessible-name",
    "object:bounds-changed",
)


def log(msg: str) -> None:
    """stderr -> the user journal. Callers pass counts, timings and event kinds only."""
    print(f"obuntu-agentd: {msg}", file=sys.stderr, flush=True)


# ---------------------------------------------------------------------------
# PSI (pressure stall information): back off when the machine is under load
# ---------------------------------------------------------------------------

def parse_pressure(text: str) -> dict[str, float]:
    out: dict[str, float] = {}
    for line in text.splitlines():
        parts = line.split()
        if not parts:
            continue
        for kv in parts[1:]:
            if kv.startswith("avg10="):
                try:
                    out[parts[0]] = float(kv[6:])
                except ValueError:
                    pass
    return out


def read_pressure(root: str | pathlib.Path = "/proc/pressure") -> dict[str, dict[str, float]]:
    out: dict[str, dict[str, float]] = {}
    for res in ("cpu", "io", "memory"):
        try:
            out[res] = parse_pressure((pathlib.Path(root) / res).read_text())
        except OSError:
            pass
    return out


def backoff_level(p: dict[str, dict[str, float]]) -> int:
    """0 normal; 1 busy (no background walks); 2 starved (also smaller, cheaper walks; serve
    a recent stale cache before walking). Thresholds are avg10 percentages."""
    cpu, io, mem = p.get("cpu", {}), p.get("io", {}), p.get("memory", {})
    if cpu.get("some", 0) >= 75 or io.get("full", 0) >= 40 or mem.get("full", 0) >= 10:
        return 2
    if cpu.get("some", 0) >= 40 or io.get("some", 0) >= 40 or mem.get("some", 0) >= 20:
        return 1
    return 0


# ---------------------------------------------------------------------------
# Hyprland events and instance discovery
# ---------------------------------------------------------------------------

def parse_event(line: str) -> tuple[str, list[str]]:
    name, _, data = line.partition(">>")
    return name.strip(), data.split(",") if data else []


def norm_addr(a: str) -> str:
    a = (a or "").strip().lower()
    if not a:
        return ""
    return a if a.startswith("0x") else "0x" + a


def find_hypr_instance(runtime: pathlib.Path) -> str | None:
    """$HYPRLAND_INSTANCE_SIGNATURE if its socket exists, else the newest live instance in
    $XDG_RUNTIME_DIR/hypr (the user service can start before Hyprland exports its env)."""
    sig = os.environ.get("HYPRLAND_INSTANCE_SIGNATURE", "").strip()
    if sig and (runtime / "hypr" / sig / ".socket2.sock").exists():
        return sig
    best: tuple[float, str] | None = None
    try:
        for d in (runtime / "hypr").iterdir():
            s2 = d / ".socket2.sock"
            if s2.exists():
                m = s2.stat().st_mtime
                if best is None or m > best[0]:
                    best = (m, d.name)
    except OSError:
        return None
    return best[1] if best else None


# ---------------------------------------------------------------------------
# The desktop model (pure: Hyprland requests and the AT-SPI walker are injected)
# ---------------------------------------------------------------------------

@dataclasses.dataclass
class CacheEntry:
    gen: int
    pid: int
    ox: int
    oy: int
    w: int
    h: int
    max_elements: int
    elements: list[UIElement]          # rects relative to the window origin at walk time
    walked_at: float
    walk_ms: float
    dirty: bool = False


Walker = Callable[[dict[str, Any], int, float], list[UIElement]]


class DesktopModel:
    def __init__(self, hypr: Callable[[str], Any], walker: Walker, *, clock: Callable[[], float] = time.monotonic,
                 max_windows: int = 8, hypr_max_age: float = 0.25) -> None:
        self.hypr = hypr
        self.walker = walker
        self.clock = clock
        self.max_windows = max_windows
        self.hypr_max_age = hypr_max_age
        self.monitors: list[dict[str, Any]] = []
        self.windows: "collections.OrderedDict[str, dict[str, Any]]" = collections.OrderedDict()
        self.active: dict[str, Any] = {}
        self.active_workspace = ""
        self.hypr_ok = False
        self.hypr_at = -1e9
        self.hypr_dirty = True
        self.cache: "collections.OrderedDict[str, CacheEntry]" = collections.OrderedDict()
        self.changed_at = -1e9          # clock() of the last event that changes what is on screen
        self._gen = 0
        self.walks = 0
        self.walk_ms_total = 0.0
        self.walk_ms_last = 0.0

    # -- spatial ----------------------------------------------------------
    def refresh_hypr(self) -> bool:
        mons = self.hypr("monitors")
        clients = self.hypr("clients")
        active = self.hypr("activewindow")
        if not isinstance(clients, list) or not isinstance(mons, list):
            self.hypr_ok = False
            return False
        self.monitors = compact_monitors(mons)
        for m in mons:
            if m.get("focused"):
                aws = m.get("activeWorkspace") or {}
                self.active_workspace = str(aws.get("name", aws.get("id", "")))
        self.active = compact_active(active)
        addr = self.active.get("address", "")
        wins: "collections.OrderedDict[str, dict[str, Any]]" = collections.OrderedDict()
        for c in clients:
            if isinstance(c, dict) and c.get("address"):
                wins[c["address"]] = compact_client(c, addr)
        self.windows = wins
        for a in list(self.cache):
            if a not in wins:
                del self.cache[a]
        self.hypr_ok = True
        self.hypr_at = self.clock()
        self.hypr_dirty = False
        return True

    def ensure_hypr(self, max_age: float | None = None) -> bool:
        age = self.clock() - self.hypr_at
        if self.hypr_dirty or age > (self.hypr_max_age if max_age is None else max_age):
            return self.refresh_hypr()
        return self.hypr_ok

    def on_hypr_event(self, name: str, args: list[str]) -> str:
        """Applies one socket2 event. Returns 'focus' | 'title' | 'refresh' | 'ignore'."""
        if name in VISUAL_EVENTS:
            self.changed_at = self.clock()
        if name == "activewindowv2":
            addr = norm_addr(args[0] if args else "")
            for a, w in self.windows.items():
                w["focused"] = a == addr
            if addr and addr in self.windows:
                w = self.windows[addr]
                self.active = {k: w[k] for k in ("address", "class", "title", "pid", "workspace", "x", "y", "w", "h")}
            elif not addr:
                self.active = {}
            else:
                self.hypr_dirty = True
                return "refresh"
            return "focus"
        if name == "windowtitlev2" and args:
            addr = norm_addr(args[0])
            title = ",".join(args[1:])
            if addr in self.windows:
                self.windows[addr]["title"] = title
            if self.active.get("address") == addr:
                self.active["title"] = title
            return "title"
        if name in HYPR_REFRESH_EVENTS:
            self.hypr_dirty = True
            return "refresh"
        return "ignore"

    # -- semantic ---------------------------------------------------------
    def mark_pid_dirty(self, pid: int) -> list[str]:
        hit = []
        for a, e in self.cache.items():
            if e.pid == pid and not e.dirty:
                e.dirty = True
                hit.append(a)
        return hit

    def entry_fresh(self, addr: str) -> bool:
        e = self.cache.get(addr)
        w = self.windows.get(addr)
        return bool(e and w and not e.dirty and e.pid == w["pid"] and (e.w, e.h) == (w["w"], w["h"]))

    def elements_entry(self, addr: str, *, max_elements: int = 65, budget_s: float = 1.0,
                       force: bool = False, stale_ok_s: float = 0.0) -> tuple[CacheEntry | None, bool]:
        """(entry, walked_now). Walks only when the cache is missing, dirty, resized or too small."""
        w = self.windows.get(addr)
        if not w:
            return None, False
        e = self.cache.get(addr)
        need = force or e is None or not self.entry_fresh(addr) or e.max_elements < max_elements
        if need and e is not None and not force and stale_ok_s > 0 and e.pid == w["pid"] \
                and (self.clock() - e.walked_at) < stale_ok_s:
            need = False
        if need:
            t0 = time.perf_counter()
            try:
                els = self.walker(dict(w), max_elements, budget_s)
            except Exception:
                els = []
            ms = (time.perf_counter() - t0) * 1000
            self._gen += 1
            rel = []
            for el in els:
                c = dataclasses.replace(el, rect=Rect(el.rect.x - w["x"], el.rect.y - w["y"], el.rect.w, el.rect.h))
                rel.append(c)
            e = CacheEntry(gen=self._gen, pid=w["pid"], ox=w["x"], oy=w["y"], w=w["w"], h=w["h"],
                           max_elements=max_elements, elements=rel, walked_at=self.clock(), walk_ms=ms)
            self.cache[addr] = e
            self.walks += 1
            self.walk_ms_total += ms
            self.walk_ms_last = ms
        assert e is not None
        self.cache.move_to_end(addr)
        while len(self.cache) > self.max_windows:
            self.cache.popitem(last=False)
        return e, need

    def stitched(self, addr: str, max_elements: int = 65) -> list[UIElement]:
        """Cached elements in global coordinates, using the window's *current* origin."""
        e, w = self.cache.get(addr), self.windows.get(addr)
        if not e or not w:
            return []
        return [dataclasses.replace(el, rect=Rect(el.rect.x + w["x"], el.rect.y + w["y"], el.rect.w, el.rect.h))
                for el in e.elements[:max_elements]]

    def find(self, ref: str) -> tuple[str, UIElement | None, str]:
        """ref 'addr/gen/id' -> (addr, element in global coords, error)."""
        try:
            addr, gen_s, eid = ref.split("/", 2)
            gen = int(gen_s)
        except (ValueError, AttributeError):
            return "", None, "bad ref"
        e = self.cache.get(addr)
        if addr not in self.windows or e is None:
            return addr, None, "stale: window gone or not cached"
        if e.gen != gen:
            return addr, None, "stale: tree changed, take a new snapshot"
        for el in self.stitched(addr, max_elements=10_000):
            if el.id == eid:
                return addr, el, ""
        return addr, None, "no such element"


# ---------------------------------------------------------------------------
# Views, redaction and wait_for conditions (pure)
# ---------------------------------------------------------------------------

@functools.lru_cache(maxsize=4096)   # same labels every snapshot; memory only, never written
def _redact(text: str) -> str:
    try:
        from ai import providers as ap
        return ap.redact_text(text)
    except Exception:
        return text


def wire_element(el: UIElement, addr: str, gen: int, *, redact: bool, remote: bool) -> dict[str, Any]:
    d = el.to_dict()
    d["clickable"] = el.clickable
    d["score"] = round(float(el.score), 2)
    d["ref"] = f"{addr}/{gen}/{el.id}"
    name, val = el.name, el.value
    if redact or remote:
        name = _redact(name)[:90]
        if val and not el.sensitive:
            val = _redact(val)[:90]
    if remote and val:
        val = HIDDEN
    d["name"] = name
    if val:
        d["value"] = val
    else:
        d.pop("value", None)
    if el._atspi_ref and not remote:
        d["atspi_ref"] = list(el._atspi_ref)
    return d


def redact_window(w: dict[str, Any]) -> dict[str, Any]:
    return {**w, "title": HIDDEN if w.get("title") else ""} if w else w


def build_view(model: DesktopModel, *, elements: bool, remote: bool, redact: bool = True,
               max_elements: int = 65, window: str = "") -> dict[str, Any]:
    wins = [dict(w) for w in model.windows.values()]
    active = dict(model.active)
    if remote:
        wins = [redact_window(w) for w in wins]
        active = redact_window(active)
    v: dict[str, Any] = {"monitors": [dict(m) for m in model.monitors], "windows": wins, "active": active,
                         "active_workspace": model.active_workspace,
                         "settled_ms": min(3_600_000, int((model.clock() - model.changed_at) * 1000))}
    if elements:
        addr = window or model.active.get("address", "")
        e = model.cache.get(addr)
        v["elements"] = [wire_element(el, addr, e.gen, redact=redact, remote=remote)
                         for el in model.stitched(addr, max_elements)] if e else []
        v["elements_window"] = addr
        v["elements_age_ms"] = int((model.clock() - e.walked_at) * 1000) if e else None
        v["elements_stale"] = bool(e and not model.entry_fresh(addr))
    return v


WINDOW_KEYS = {"class", "address", "title_contains", "workspace"}
ELEMENT_KEYS = {"name", "name_contains", "role", "focused", "editable"}


def validate_condition(c: Any) -> str:
    """Returns the condition kind ('window' | 'element' | 'workspace') or raises ValueError."""
    if not isinstance(c, dict):
        raise ValueError("condition must be an object")
    state = c.get("state", "exists")
    if "window" in c:
        if not isinstance(c["window"], dict) or not c["window"] or set(c["window"]) - WINDOW_KEYS:
            raise ValueError(f"window condition keys: {sorted(WINDOW_KEYS)}")
        if state not in ("exists", "gone", "focused"):
            raise ValueError("window state: exists | gone | focused")
        return "window"
    if "element" in c:
        if not isinstance(c["element"], dict) or not c["element"] or set(c["element"]) - ELEMENT_KEYS:
            raise ValueError(f"element condition keys: {sorted(ELEMENT_KEYS)}")
        if state not in ("exists", "gone"):
            raise ValueError("element state: exists | gone")
        return "element"
    if "workspace" in c:
        return "workspace"
    raise ValueError("condition needs window, element or workspace")


def _win_match(w: dict[str, Any], q: dict[str, Any]) -> bool:
    if "class" in q and str(w.get("class", "")).lower() != str(q["class"]).lower():
        return False
    if "address" in q and norm_addr(str(w.get("address", ""))) != norm_addr(str(q["address"])):
        return False
    if "workspace" in q and str(w.get("workspace", "")) != str(q["workspace"]):
        return False
    if "title_contains" in q and str(q["title_contains"]).lower() not in str(w.get("title", "")).lower():
        return False
    return True


def _el_match(e: dict[str, Any], q: dict[str, Any]) -> bool:
    name = str(e.get("name", "")).lower()
    if "name" in q and name != str(q["name"]).lower():
        return False
    if "name_contains" in q and str(q["name_contains"]).lower() not in name:
        return False
    if "role" in q and str(e.get("role", "")).lower() != str(q["role"]).lower():
        return False
    if "focused" in q and bool(e.get("focused")) != bool(q["focused"]):
        return False
    if "editable" in q and bool(e.get("editable")) != bool(q["editable"]):
        return False
    return True


def evaluate(c: dict[str, Any], view: dict[str, Any]) -> tuple[bool, Any]:
    """Pure check of one condition against a view (the same, possibly redacted, view the caller gets)."""
    kind = validate_condition(c)
    state = c.get("state", "exists")
    if kind == "window":
        q = c["window"]
        if state == "focused":
            a = view.get("active") or {}
            return (True, a) if a and _win_match(a, q) else (False, None)
        hits = [w for w in view.get("windows", []) if _win_match(w, q)]
        if state == "exists":
            return (True, hits[0]) if hits else (False, None)
        return (not hits, None)
    if kind == "element":
        hits = [e for e in view.get("elements", []) if _el_match(e, c["element"])]
        if state == "exists":
            return (True, hits[0]) if hits else (False, None)
        return (not hits, None)
    want = str(c["workspace"])
    return (str(view.get("active_workspace", "")) == want, {"workspace": want})


# ---------------------------------------------------------------------------
# Actions (defaults use Pilot's own AT-SPI / Hyprland paths; tests inject fakes)
# ---------------------------------------------------------------------------

class Actions:
    def invoke(self, el: UIElement) -> tuple[bool, str]:
        from .perception import atspi_invoke_click
        return atspi_invoke_click(el)

    def set_text(self, el: UIElement, text: str, focus: bool) -> tuple[str, str, bool]:
        from .perception import atspi_set_text
        return atspi_set_text(el, text, focus=focus)

    def grab_focus(self, el: UIElement) -> bool:
        if el._atspi_node is not None:
            from .perception import _atspi_grab_focus
            return _atspi_grab_focus(el._atspi_node)
        if el._atspi_ref:
            return _dbus_grab_focus(*el._atspi_ref)
        return False

    def dispatch(self, args: str) -> tuple[bool, str]:
        from .hypr_ipc import hypr_dispatch
        return hypr_dispatch(args)


_A11Y_CONN: Any = None


def _dbus_grab_focus(bus: str, path: str) -> bool:
    global _A11Y_CONN
    try:
        import dbus  # type: ignore
        if _A11Y_CONN is None:
            addr = dbus.SessionBus().get_object("org.a11y.Bus", "/org/a11y/bus").GetAddress(dbus_interface="org.a11y.Bus")
            _A11Y_CONN = dbus.bus.BusConnection(str(addr))
        obj = _A11Y_CONN.get_object(bus, path, introspect=False)
        return bool(obj.GrabFocus(dbus_interface="org.a11y.atspi.Component", timeout=1.0))
    except Exception:
        return False


def _policy_block() -> str:
    try:
        from ai import providers as ap
        if ap.load_computer_policy().get("enabled") is False:
            return "computer control is disabled in /etc/obuntu/ai-policy.toml"
    except Exception:
        pass
    return ""


def stop_requested() -> str:
    why = _policy_block()
    if why:
        return why
    if ABORT_FLAG_PATH.exists():
        return "stopped by the user (Pilot abort is set)"
    if PAUSE_FLAG_PATH.exists():
        return "paused by the user"
    return ""


# ---------------------------------------------------------------------------
# Event loop (GLib: one thread, shared with libatspi's D-Bus dispatch)
# ---------------------------------------------------------------------------

class GLibLoop:
    def __init__(self) -> None:
        import gi
        from gi.repository import GLib  # type: ignore
        del gi
        self.G = GLib
        self.loop = GLib.MainLoop()

    def add_reader(self, fd: int, cb: Callable[[], bool]) -> int:
        G = self.G
        return G.unix_fd_add_full(G.PRIORITY_DEFAULT, fd, G.IOCondition.IN | G.IOCondition.HUP | G.IOCondition.ERR,
                                  lambda _fd, _cond: bool(cb()))

    def remove(self, sid: int | None) -> None:
        if sid:
            try:
                self.G.source_remove(sid)
            except Exception:
                pass

    def call_later(self, sec: float, cb: Callable[[], Any]) -> dict[str, Any]:
        h: dict[str, Any] = {"id": None}

        def fire() -> bool:
            h["id"] = None
            cb()
            return False
        h["id"] = self.G.timeout_add(max(0, int(sec * 1000)), fire)
        return h

    def cancel(self, h: dict[str, Any] | None) -> None:
        if h and h.get("id") is not None:
            self.remove(h["id"])
            h["id"] = None

    def run(self) -> None:
        self.loop.run()

    def quit(self) -> None:
        self.loop.quit()


# ---------------------------------------------------------------------------
# The daemon
# ---------------------------------------------------------------------------

@dataclasses.dataclass
class Client:
    sock: socket.socket
    remote: bool
    buf: bytes = b""
    sid: int | None = None
    closed: bool = False


@dataclasses.dataclass
class Waiter:
    client: Client
    req_id: Any
    cond: dict[str, Any]
    kind: str
    started: float
    timer: dict[str, Any] | None = None
    remote: bool = False


def peer_uid(sock: socket.socket) -> int:
    creds = sock.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, struct.calcsize("3i"))
    return struct.unpack("3i", creds)[1]


def is_vm() -> bool:
    try:
        return subprocess.run(["systemd-detect-virt", "--vm", "--quiet"], timeout=3).returncode == 0
    except Exception:
        return False


def rss_kb() -> int:
    try:
        for line in pathlib.Path("/proc/self/status").read_text().splitlines():
            if line.startswith("VmRSS:"):
                return int(line.split()[1])
    except OSError:
        pass
    return 0


class Agentd:
    WARM_DELAY = 0.15        # background re-walk after AT-SPI events (backoff level 0)
    WARM_MIN_INTERVAL = 0.4
    WAITER_DELAY = 0.05      # re-walk delay while a wait_for needs elements
    HYPR_DEBOUNCE = 0.015
    PSI_INTERVAL = 2.0

    def __init__(self, model: DesktopModel, loop: Any, *, socket_path: pathlib.Path,
                 actions: Actions | None = None, warm: bool = True, max_elements: int = 65,
                 pressure: Callable[[], dict[str, dict[str, float]]] = read_pressure,
                 runtime: pathlib.Path | None = None) -> None:
        self.model = model
        self.loop = loop
        self.socket_path = socket_path
        self.actions = actions or Actions()
        self.warm = warm
        self.max_elements = max_elements
        self.pressure_fn = pressure
        self.runtime = runtime or socket_path.parent.parent
        self.listeners: list[tuple[socket.socket, int, bool]] = []
        self.clients: list[Client] = []
        self.waiters: list[Waiter] = []
        self.level = 0
        self.pressure: dict[str, dict[str, float]] = {}
        self.started = time.monotonic()
        self.events = collections.Counter()
        self.hypr_sock: socket.socket | None = None
        self.hypr_sid: int | None = None
        self.hypr_buf = b""
        self._refresh_t: dict[str, Any] | None = None
        self._walk_t: dict[str, Any] | None = None
        self._walk_due = 0.0
        self._reconnect_t: dict[str, Any] | None = None
        self._psi_t: dict[str, Any] | None = None
        self._last_walk = -1e9
        self._pid_by_app: dict[str, int] = {}
        self.atspi_on = False
        self.vsock_port: int | None = None
        self._atspi_listener: Any = None

    # -- listeners --------------------------------------------------------
    def listen_unix(self) -> None:
        p = self.socket_path
        p.parent.mkdir(parents=True, exist_ok=True)
        os.chmod(p.parent, 0o700)
        if p.exists() or p.is_symlink():
            with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as probe:
                probe.settimeout(0.3)
                try:
                    probe.connect(str(p))
                    raise SystemExit("obuntu-agentd: already running")
                except (ConnectionRefusedError, FileNotFoundError, socket.timeout):
                    p.unlink(missing_ok=True)
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        old = os.umask(0o177)
        try:
            s.bind(str(p))
        finally:
            os.umask(old)
        os.chmod(p, 0o600)
        s.listen(8)
        s.setblocking(False)
        self.listeners.append((s, self.loop.add_reader(s.fileno(), lambda: self._accept(s, remote=False)), False))

    def listen_vsock(self, port: int, *, vm_check: Callable[[], bool] = is_vm) -> bool:
        """VM-only AF_VSOCK listener for the host (CID 2). Refuses on bare metal."""
        if not vm_check():
            log("vsock refused: not running inside a VM")
            return False
        if not hasattr(socket, "AF_VSOCK"):
            log("vsock unavailable in this Python")
            return False
        try:
            s = socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM)
            s.bind((VMADDR_CID_ANY, int(port)))
            s.listen(4)
            s.setblocking(False)
        except OSError as e:
            log(f"vsock listen failed: {type(e).__name__}")
            return False
        self.vsock_port = int(port)
        self.listeners.append((s, self.loop.add_reader(s.fileno(), lambda: self._accept(s, remote=True)), True))
        log(f"vsock listening on port {int(port)} (host CID only, names redacted)")
        return True

    def _accept(self, ls: socket.socket, *, remote: bool) -> bool:
        try:
            cs, addr = ls.accept()
        except (BlockingIOError, InterruptedError):
            return True
        except OSError:
            return True
        if not self.peer_allowed(cs, addr, remote=remote) or len(self.clients) >= MAX_CLIENTS:
            cs.close()
            return True
        cs.setblocking(False)
        c = Client(sock=cs, remote=remote)
        c.sid = self.loop.add_reader(cs.fileno(), lambda: self._readable(c))
        self.clients.append(c)
        return True

    @staticmethod
    def peer_allowed(cs: Any, addr: Any, *, remote: bool) -> bool:
        if remote:
            return isinstance(addr, tuple) and len(addr) >= 1 and addr[0] == VMADDR_CID_HOST
        try:
            return peer_uid(cs) == os.getuid()
        except OSError:
            return False

    def _readable(self, c: Client) -> bool:
        if c.closed:
            return False
        try:
            chunk = c.sock.recv(65536)
        except (BlockingIOError, InterruptedError):
            return True
        except OSError:
            chunk = b""
        if not chunk:
            self._close(c)
            return False
        c.buf += chunk
        if len(c.buf) > MAX_LINE and b"\n" not in c.buf:
            self._close(c)
            return False
        while b"\n" in c.buf and not c.closed:
            line, c.buf = c.buf.split(b"\n", 1)
            if not line.strip():
                continue
            try:
                req = json.loads(line.decode("utf-8"))
                if not isinstance(req, dict):
                    raise ValueError
            except (ValueError, UnicodeDecodeError):
                self._send(c, {"ok": False, "error": "bad request"})
                continue
            ans = self.handle(req, c)
            if ans is not None:
                self._send(c, ans)
        return not c.closed

    def _send(self, c: Client, d: dict[str, Any]) -> None:
        if c.closed:
            return
        data = (json.dumps(d, separators=(",", ":"), ensure_ascii=False) + "\n").encode("utf-8")
        try:
            c.sock.setblocking(True)
            c.sock.settimeout(2.0)
            c.sock.sendall(data)
            c.sock.setblocking(False)
        except OSError:
            self._close(c)

    def _close(self, c: Client) -> None:
        if c.closed:
            return
        c.closed = True
        for w in [w for w in self.waiters if w.client is c]:
            self.loop.cancel(w.timer)
            self.waiters.remove(w)
        self.loop.remove(c.sid)
        c.sid = None
        try:
            c.sock.close()
        except OSError:
            pass
        if c in self.clients:
            self.clients.remove(c)

    # -- requests ---------------------------------------------------------
    def handle(self, req: dict[str, Any], c: Client) -> dict[str, Any] | None:
        rid = req.get("id")
        method = str(req.get("method", ""))
        params = req.get("params") or {}
        if not isinstance(params, dict):
            return {"id": rid, "ok": False, "error": "params must be an object"}
        remote = c.remote or bool(params.get("as_remote"))
        self.events["req:" + method if method in ("ping", "status", "snapshot", "elements", "act", "wait_for") else "req:?"] += 1
        try:
            if method == "ping":
                out: dict[str, Any] | None = {"ok": True, "proto": PROTO}
            elif method == "status":
                out = self.status(remote)
            elif method == "snapshot":
                out = self.snapshot(params, remote)
            elif method == "elements":
                out = self.elements(params, remote)
            elif method == "act":
                out = self.act(params, remote)
            elif method == "wait_for":
                out = self.wait_for(params, c, rid, remote)
            else:
                out = {"ok": False, "error": f"unknown method (ping, status, snapshot, elements, act, wait_for)"}
        except ValueError as e:
            out = {"ok": False, "error": str(e)[:200]}
        except Exception as e:  # never die on one bad request; never echo request contents
            log(f"request {method or '?'} failed: {type(e).__name__}")
            out = {"ok": False, "error": f"internal error ({type(e).__name__})"}
        if out is not None:
            out["id"] = rid
        return out

    def _max_el(self, params: dict[str, Any]) -> int:
        n = int(params.get("max_elements", self.max_elements) or self.max_elements)
        n = max(1, min(n, 200))
        return min(n, 40) if self.level >= 2 else n

    def _walk_budget(self) -> float:
        return 0.5 if self.level >= 2 else 1.0

    def _ensure_elements(self, addr: str, max_el: int, *, force: bool = False) -> None:
        stale_ok = 5.0 if self.level >= 2 else 0.0
        _, walked = self.model.elements_entry(addr, max_elements=max_el, budget_s=self._walk_budget(),
                                              force=force, stale_ok_s=stale_ok)
        if walked:
            self._last_walk = time.monotonic()

    def snapshot(self, params: dict[str, Any], remote: bool) -> dict[str, Any]:
        t0 = time.perf_counter()
        if not self.model.ensure_hypr():
            return {"ok": False, "error": "Hyprland not reachable"}
        want_el = bool(params.get("elements", True))
        max_el = self._max_el(params)
        addr = self.model.active.get("address", "")
        if want_el and addr:
            self._ensure_elements(addr, max_el, force=bool(params.get("fresh")))
        v = build_view(self.model, elements=want_el, remote=remote, redact=bool(params.get("redact", True)),
                       max_elements=max_el)
        cur = self.model.hypr("cursorpos") if params.get("cursor", True) else None
        v["cursor"] = [int(cur.get("x", 0)), int(cur.get("y", 0))] if isinstance(cur, dict) else [0, 0]
        v.update(ok=True, backoff=self.level, ms=round((time.perf_counter() - t0) * 1000, 2))
        return v

    def elements(self, params: dict[str, Any], remote: bool) -> dict[str, Any]:
        if not self.model.ensure_hypr():
            return {"ok": False, "error": "Hyprland not reachable"}
        win = str(params.get("window", "active") or "active")
        addr = self.model.active.get("address", "") if win == "active" else norm_addr(win)
        if addr not in self.model.windows:
            return {"ok": False, "error": "no such window"}
        max_el = self._max_el(params)
        self._ensure_elements(addr, max_el, force=bool(params.get("fresh")))
        v = build_view(self.model, elements=True, remote=remote, redact=bool(params.get("redact", True)),
                       max_elements=max_el, window=addr)
        return {"ok": True, "window": addr, "elements": v["elements"], "elements_age_ms": v["elements_age_ms"],
                "elements_stale": v["elements_stale"], "backoff": self.level}

    def act(self, params: dict[str, Any], remote: bool) -> dict[str, Any]:
        why = stop_requested()
        if why:
            return {"ok": False, "error": why}
        op = str(params.get("op", ""))
        if op == "dispatch":
            disp = str(params.get("dispatcher", ""))
            arg = str(params.get("arg", ""))
            if disp not in ALLOWED_DISPATCHERS:
                return {"ok": False, "error": f"dispatcher not allowed (allowed: {', '.join(sorted(ALLOWED_DISPATCHERS))})"}
            if not DISPATCH_ARG_RE.match(arg):
                return {"ok": False, "error": "dispatcher argument has characters that are not allowed"}
            ok, _ = self.actions.dispatch(f"{disp} {arg}".strip())
            self.model.hypr_dirty = True
            return {"ok": ok, "method": "hyprland", "msg": f"dispatch {disp}" if ok else "dispatch failed"}
        if op == "focus" and params.get("window"):
            addr = norm_addr(str(params["window"]))
            self.model.ensure_hypr()
            if addr not in self.model.windows:
                return {"ok": False, "error": "no such window"}
            ok, _ = self.actions.dispatch(f"focuswindow address:{addr}")
            self.model.hypr_dirty = True
            return {"ok": ok, "method": "hyprland", "msg": "focuswindow" if ok else "focuswindow failed"}
        if op not in ("invoke", "set_text", "focus"):
            return {"ok": False, "error": "op: invoke | set_text | focus | dispatch"}
        self.model.ensure_hypr()
        addr, el, err = self.model.find(str(params.get("ref", "")))
        if el is None:
            return {"ok": False, "error": err}
        if el.sensitive:
            return {"ok": False, "error": "refused: password field"}
        e = self.model.cache.get(addr)
        try:
            if op == "invoke":
                ok, msg = self.actions.invoke(el)
                out = {"ok": ok, "method": "atspi", "msg": "AT-SPI action" if ok else "AT-SPI action failed"}
                if not remote:
                    out["detail"] = msg
                return out
            if op == "set_text":
                if not el.editable:
                    return {"ok": False, "error": "element is not editable"}
                text = params.get("text")
                if not isinstance(text, str) or len(text) > 10_000:
                    return {"ok": False, "error": "text must be a string (max 10000 chars)"}
                st, msg, focused = self.actions.set_text(el, text, bool(params.get("focus")))
                out = {"ok": st == "ok", "status": st, "focused": focused, "method": "atspi",
                       "msg": "AT-SPI set_text" if st == "ok" else f"AT-SPI set_text {st}"}
                if not remote:
                    out["detail"] = msg
                return out
            ok = self.actions.grab_focus(el)
            return {"ok": ok, "method": "atspi", "msg": "focused" if ok else "grab_focus failed"}
        finally:
            if e is not None:
                e.dirty = True  # the UI probably changed; next read re-walks
                self._schedule_walk()

    def wait_for(self, params: dict[str, Any], c: Client, rid: Any, remote: bool) -> dict[str, Any] | None:
        cond = params.get("condition")
        kind = validate_condition(cond)
        within = float(params.get("within", 5.0) or 5.0)
        within = max(0.0, min(within, MAX_WAIT_S))
        w = Waiter(client=c, req_id=rid, cond=cond, kind=kind, started=time.monotonic(), remote=remote)
        self.model.ensure_hypr()
        if kind == "element":
            addr = self.model.active.get("address", "")
            if addr:
                self._ensure_elements(addr, self.max_elements)
        done = self._check(w)
        if done is not None:
            return done
        w.timer = self.loop.call_later(within, lambda: self._expire(w))
        self.waiters.append(w)
        return None

    def _view_for(self, w: Waiter) -> dict[str, Any]:
        return build_view(self.model, elements=w.kind == "element", remote=w.remote, max_elements=self.max_elements)

    def _check(self, w: Waiter) -> dict[str, Any] | None:
        if w.kind == "element" and not self.model.entry_fresh(self.model.active.get("address", "")):
            return None  # judge elements only on a fresh tree (a walk is scheduled)
        ok, matched = evaluate(w.cond, self._view_for(w))
        if not ok:
            return None
        return {"id": w.req_id, "ok": True, "matched": matched,
                "waited_ms": int((time.monotonic() - w.started) * 1000)}

    def _expire(self, w: Waiter) -> None:
        if w in self.waiters:
            self.waiters.remove(w)
            self._send(w.client, {"id": w.req_id, "ok": False, "error": "timeout",
                                  "waited_ms": int((time.monotonic() - w.started) * 1000)})

    def notify_change(self) -> None:
        for w in list(self.waiters):
            if w not in self.waiters:
                continue
            ans = self._check(w)
            if ans is not None:
                self.waiters.remove(w)
                self.loop.cancel(w.timer)
                self._send(w.client, ans)
        if any(w.kind == "element" for w in self.waiters):
            addr = self.model.active.get("address", "")
            if addr and not self.model.entry_fresh(addr):
                self._schedule_walk()

    def status(self, remote: bool) -> dict[str, Any]:
        m = self.model
        return {
            "ok": True, "proto": PROTO, "pid": os.getpid(), "uptime_s": int(time.monotonic() - self.started),
            "rss_kb": rss_kb(), "backoff": self.level, "pressure": self.pressure,
            "hyprland": m.hypr_ok, "atspi_events": self.atspi_on, "windows": len(m.windows),
            "cached_windows": len(m.cache), "walks": m.walks,
            "walk_ms_avg": round(m.walk_ms_total / m.walks, 2) if m.walks else None,
            "walk_ms_last": round(m.walk_ms_last, 2), "events": dict(self.events),
            "clients": len(self.clients), "waiters": len(self.waiters), "vsock_port": self.vsock_port,
            "warm": self.warm,
        }

    # -- Hyprland socket2 -------------------------------------------------
    def connect_hypr(self) -> bool:
        sig = find_hypr_instance(self.runtime)
        if not sig:
            self._retry_hypr()
            return False
        os.environ["HYPRLAND_INSTANCE_SIGNATURE"] = sig   # hypr_ipc reads it for requests
        try:
            s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            s.connect(str(self.runtime / "hypr" / sig / ".socket2.sock"))
            s.setblocking(False)
        except OSError:
            self._retry_hypr()
            return False
        self.hypr_sock, self.hypr_buf = s, b""
        self.hypr_sid = self.loop.add_reader(s.fileno(), self._hypr_readable)
        self.model.hypr_dirty = True
        self.model.refresh_hypr()
        self._schedule_walk(0.0)
        return True

    def _retry_hypr(self) -> None:
        if self._reconnect_t is None or self._reconnect_t.get("id") is None:
            self._reconnect_t = self.loop.call_later(2.0, self.connect_hypr)

    def _hypr_readable(self) -> bool:
        try:
            chunk = self.hypr_sock.recv(65536) if self.hypr_sock else b""
        except (BlockingIOError, InterruptedError):
            return True
        except OSError:
            chunk = b""
        if not chunk:
            log("Hyprland event socket closed; reconnecting")
            self.loop.remove(self.hypr_sid)
            self.hypr_sid = None
            if self.hypr_sock:
                self.hypr_sock.close()
            self.hypr_sock = None
            self.model.hypr_ok = False
            self._retry_hypr()
            return False
        self.hypr_buf += chunk
        lines = self.hypr_buf.split(b"\n")
        self.hypr_buf = lines.pop()
        self.feed_hypr_lines([ln.decode("utf-8", "replace") for ln in lines])
        return True

    def feed_hypr_lines(self, lines: list[str]) -> None:
        need_refresh = focus = changed = False
        for ln in lines:
            if not ln:
                continue
            name, args = parse_event(ln)
            kind = self.model.on_hypr_event(name, args)
            if kind != "ignore":
                self.events["hypr"] += 1
            need_refresh |= kind == "refresh"
            focus |= kind == "focus"
            changed |= kind in ("focus", "title")
        if need_refresh and (self._refresh_t is None or self._refresh_t.get("id") is None):
            self._refresh_t = self.loop.call_later(self.HYPR_DEBOUNCE, self._do_refresh)
        if focus:
            self._schedule_walk()
        if changed:
            self.notify_change()

    def _do_refresh(self) -> None:
        self.model.refresh_hypr()
        self._schedule_walk()
        self.notify_change()

    # -- AT-SPI -----------------------------------------------------------
    def start_atspi(self) -> bool:
        try:
            import gi
            gi.require_version("Atspi", "2.0")
            from gi.repository import Atspi  # type: ignore
            Atspi.init()
            lst = Atspi.EventListener.new(self._on_atspi_event)
            for ev in ATSPI_EVENTS:
                lst.register(ev)
            self._atspi_listener = lst
            self.atspi_on = True
        except Exception as e:
            log(f"AT-SPI events unavailable ({type(e).__name__}); elements refresh on demand only")
            self.atspi_on = False
        return self.atspi_on

    def _event_pid(self, ev: Any) -> int:
        for attr in ("sender", "source"):
            obj = getattr(ev, attr, None)
            if obj is None:
                continue
            key = ""
            try:
                key = str(obj.app.bus_name) if obj.app is not None else ""
            except Exception:
                key = ""
            if key and key in self._pid_by_app:
                return self._pid_by_app[key]
            try:
                pid = int(obj.get_process_id())
            except Exception:
                pid = 0
            if pid > 0:
                if key:
                    if len(self._pid_by_app) > 512:
                        self._pid_by_app.clear()
                    self._pid_by_app[key] = pid
                return pid
        return 0

    def _on_atspi_event(self, ev: Any) -> None:
        self.events["atspi"] += 1
        self.on_app_changed(self._event_pid(ev))

    def on_app_changed(self, pid: int) -> None:
        if not pid:
            return
        hit = self.model.mark_pid_dirty(pid)
        if hit and self.model.active.get("address") in hit:
            self._schedule_walk()

    def _schedule_walk(self, delay: float | None = None) -> None:
        """Throttled (not debounced, so a stream of events cannot starve it) background re-walk of
        the focused window. Only while warm at backoff 0, or while a wait_for needs elements."""
        wanted = any(w.kind == "element" for w in self.waiters)
        if not wanted and not (self.warm and self.level == 0):
            return
        if delay is None:
            delay = self.WAITER_DELAY if wanted else self.WARM_DELAY
            if wanted and self.level >= 1:
                delay = 0.3
        now = time.monotonic()
        since = now - self._last_walk
        min_iv = self.WAITER_DELAY * 2 if wanted else self.WARM_MIN_INTERVAL
        delay = max(0.0, delay, min_iv - since)
        due = now + delay
        if self._walk_t is not None and self._walk_t.get("id") is not None:
            if due >= self._walk_due - 0.01:
                return
            self.loop.cancel(self._walk_t)
        self._walk_due = due
        self._walk_t = self.loop.call_later(delay, self._do_walk)

    def _do_walk(self) -> None:
        self._walk_due = 0.0
        addr = self.model.active.get("address", "")
        if not addr:
            return
        if self.model.hypr_dirty:
            self.model.refresh_hypr()
        if addr in self.model.windows and not self.model.entry_fresh(addr):
            self._ensure_elements(addr, self.max_elements)
        self.notify_change()

    # -- PSI --------------------------------------------------------------
    def poll_pressure(self) -> None:
        try:
            self.pressure = self.pressure_fn()
        except Exception:
            self.pressure = {}
        lvl = backoff_level(self.pressure)
        if lvl != self.level:
            log(f"pressure back-off level {self.level} -> {lvl}")
            self.level = lvl
        self._psi_t = self.loop.call_later(self.PSI_INTERVAL, self.poll_pressure)

    # -- lifecycle --------------------------------------------------------
    def start(self, *, atspi: bool = True, hypr: bool = True) -> None:
        self.listen_unix()
        if hypr:
            self.connect_hypr()
        if atspi:
            self.start_atspi()
        self.poll_pressure()

    def close(self) -> None:
        for c in list(self.clients):
            self._close(c)
        for s, sid, _ in self.listeners:
            self.loop.remove(sid)
            s.close()
        self.listeners.clear()
        for t in (self._refresh_t, self._walk_t, self._reconnect_t, self._psi_t):
            self.loop.cancel(t)
        if self.hypr_sid:
            self.loop.remove(self.hypr_sid)
        if self.hypr_sock:
            self.hypr_sock.close()
        if self._atspi_listener is not None:
            for ev in ATSPI_EVENTS:
                try:
                    self._atspi_listener.deregister(ev)
                except Exception:
                    pass
        try:
            if self.socket_path.is_socket():
                self.socket_path.unlink()
        except OSError:
            pass


def default_walker(win: dict[str, Any], max_elements: int, budget_s: float) -> list[UIElement]:
    """Pilot's own walker (Rust waypilot-core first, Python AT-SPI fallback), unredacted in memory:
    redaction happens per caller when a view is built."""
    from .perception import collect_atspi_elements
    return collect_atspi_elements(win, max_elements=max_elements, budget_s=budget_s, redact_pii=False)


def default_hypr(cmd: str) -> Any:
    from .hypr_ipc import hypr_request
    return hypr_request(cmd, as_json=True, timeout=0.8)


def call_cli(argv: list[str]) -> int:
    """`obuntu-agentd call METHOD [JSON-PARAMS] [--remote]`: one request to the running daemon."""
    from . import agentd_client
    if not argv:
        print("usage: obuntu-agentd call METHOD [JSON-PARAMS] [--remote]", file=sys.stderr)
        return 2
    remote = "--remote" in argv
    argv = [a for a in argv if a != "--remote"]
    params = json.loads(argv[1]) if len(argv) > 1 else {}
    if remote:
        params["as_remote"] = True
    timeout = float(params.get("within", 0) or 0) + 5.0
    try:
        d = agentd_client.call(argv[0], timeout=timeout, **params)
    except agentd_client.AgentdError as e:
        print(json.dumps({"ok": False, "error": str(e)}))
        return 3
    print(json.dumps(d, ensure_ascii=False))
    return 0 if d.get("ok") else 1


def main(argv: list[str] | None = None) -> int:
    argv = sys.argv[1:] if argv is None else argv
    if argv and argv[0] == "call":
        return call_cli(argv[1:])
    ap = argparse.ArgumentParser(prog="obuntu-agentd", description="Obuntu agent layer: live desktop model")
    ap.add_argument("--socket", type=pathlib.Path, help="unix socket (default $XDG_RUNTIME_DIR/obuntu/agentd.sock)")
    ap.add_argument("--vsock-port", type=int, default=int(os.environ.get("OBUNTU_AGENTD_VSOCK_PORT", "0") or 0),
                    help=f"also listen on AF_VSOCK (VMs only; host CID only; e.g. {DEFAULT_VSOCK_PORT})")
    ap.add_argument("--no-atspi", action="store_true", help="do not subscribe to AT-SPI events")
    ap.add_argument("--no-warm", action="store_true", help="never re-walk in the background (on demand only)")
    ap.add_argument("--max-elements", type=int, default=65)
    a = ap.parse_args(argv)
    os.environ["OBUNTU_AGENTD_SELF"] = "1"   # perception inside the daemon must never call the daemon
    os.umask(0o077)
    from . import agentd_client
    sock = a.socket or agentd_client.socket_path()
    runtime = pathlib.Path(os.environ.get("XDG_RUNTIME_DIR", "") or f"/run/user/{os.getuid()}")
    loop = GLibLoop()
    model = DesktopModel(default_hypr, default_walker)
    d = Agentd(model, loop, socket_path=sock, warm=not a.no_warm, max_elements=a.max_elements, runtime=runtime)
    d.start(atspi=not a.no_atspi)
    if a.vsock_port:
        d.listen_vsock(a.vsock_port)
    import signal
    for sig in (signal.SIGTERM, signal.SIGINT):
        loop.G.unix_signal_add(loop.G.PRIORITY_HIGH, sig, lambda *_: (loop.quit(), False)[1])
    log(f"ready (atspi events {'on' if d.atspi_on else 'off'}, hyprland {'up' if model.hypr_ok else 'waiting'}, "
        f"rss {rss_kb()} kB)")
    try:
        loop.run()
    finally:
        d.close()
        log("stopped")
    return 0


if __name__ == "__main__":
    sys.exit(main())
