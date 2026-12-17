"""
Obuntu Agent API: a typed, machine-readable view of the desktop's settings and state.

AI models (Obuntu Pilot, the goal planner, external agents over MCP) READ the OS state here and
CHANGE settings directly, with verification, instead of hunting for toggles on screen.

Every capability has an id ("audio.volume"), a description, a JSON schema for its value, a
get(), an optional set() that calls the same obuntu-* CLI (or system tool) the Quickshell panels
use, and a safety class:

  safe     the model may change it (Pilot still logs it to the audit trail)
  confirm  needs the person's OK first: Pilot's approval card, `obuntu-do --yes`, or the MCP
           confirmation card. Things that can cut the network, strand the pointer or change
           what the screen looks like in a way that is hard to undo.

apply() reads the value before, runs set(), then re-reads with a short poll and returns
{ok, before, after, verified}, so the model knows whether it really worked.

Reads are fast (one short subprocess or file read each, run in a thread pool for snapshots)
and degrade gracefully: anything missing is {"available": false, "reason": ...}.

Privacy: no secrets are ever read (no Wi-Fi passwords, VPN keys, tokens, clipboard, notification
bodies). Personal names (Wi-Fi networks, VPN names, window titles, device and monitor names,
your own wallpaper files) are hidden unless a LOCAL caller passes include_names=True. The MCP
server never does.

CLIs: obuntu-state (read) and obuntu-do (change). Experimental: docs/feature-status.json
(obuntu-agent-api).
"""
from __future__ import annotations

import concurrent.futures as cf
import dataclasses
import json
import os
import pathlib
import re
import shutil
import subprocess
import threading
import time
from typing import Any, Callable

SAFE, CONFIRM = "safe", "confirm"
READ_TIMEOUT = 0.8          # one read's subprocess; the snapshot deadline is the real budget
SET_TIMEOUT = 30.0
SNAPSHOT_DEADLINE = 1.5
POLL_INTERVAL = 0.15
HIDDEN = "[hidden]"
THEMES_DIR = pathlib.Path("/usr/share/obuntu/themes")


class Unavailable(Exception):
    """The value cannot be read (tool missing, no hardware, timed out). Message is the reason."""


class InvalidValue(ValueError):
    """The requested value does not fit the capability's schema."""


class SetFailed(RuntimeError):
    """The CLI that changes the setting refused or failed."""


# ---------------------------------------------------------------------------
# Context: how commands run and files are found (everything injectable for tests)
# ---------------------------------------------------------------------------

@dataclasses.dataclass
class Result:
    rc: int
    out: str = ""
    err: str = ""


Runner = Callable[[list[str], float], Result]


def default_runner(argv: list[str], timeout: float) -> Result:
    try:
        r = subprocess.run(argv, capture_output=True, text=True, timeout=timeout, stdin=subprocess.DEVNULL)
    except FileNotFoundError:
        raise Unavailable(f"{argv[0]} is not installed") from None
    except subprocess.TimeoutExpired:
        raise Unavailable(f"{argv[0]} timed out") from None
    except OSError as e:
        raise Unavailable(f"{argv[0]}: {e.strerror or e}") from None
    return Result(r.returncode, r.stdout or "", r.stderr or "")


def default_spawn(argv: list[str]) -> None:
    """Fire-and-forget feedback (the on-screen OSD after a change). Never fails the caller."""
    try:
        subprocess.Popen(argv, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                         start_new_session=True)
    except OSError:
        pass


class Ctx:
    """Where to look and how to run things. One Ctx per snapshot / apply; memoises shared reads
    (one `hyprctl -j clients` feeds windows.list, apps.running and windows.focused)."""

    def __init__(self, *, runner: Runner | None = None, spawn: Callable[[list[str]], None] | None = None,
                 include_names: bool = False, env: dict[str, str] | None = None,
                 read_timeout: float = READ_TIMEOUT, set_timeout: float = SET_TIMEOUT,
                 sleep: Callable[[float], None] = time.sleep, clock: Callable[[], float] = time.monotonic,
                 sys_root: str = "/sys", tmp_dir: str = "/tmp", themes_dir: pathlib.Path | None = None) -> None:
        self.runner = runner or default_runner
        self.spawn = spawn or default_spawn
        self.include_names = include_names
        self.env = dict(os.environ if env is None else env)
        self.read_timeout = read_timeout
        self.set_timeout = set_timeout
        self.sleep = sleep
        self.clock = clock
        self.sys_root = pathlib.Path(sys_root)
        self.tmp_dir = pathlib.Path(tmp_dir)
        self.themes_dir = themes_dir or THEMES_DIR
        self._memo: dict[str, Any] = {}
        self._locks: dict[str, threading.Lock] = {}
        self._guard = threading.Lock()

    # --- paths ------------------------------------------------------------------
    @property
    def home(self) -> pathlib.Path:
        return pathlib.Path(self.env.get("HOME") or pathlib.Path.home())

    @property
    def config(self) -> pathlib.Path:
        return pathlib.Path(self.env.get("XDG_CONFIG_HOME") or self.home / ".config")

    @property
    def obuntu_config(self) -> pathlib.Path:
        return self.config / "obuntu"

    @property
    def state(self) -> pathlib.Path:
        return pathlib.Path(self.env.get("XDG_STATE_HOME") or self.home / ".local/state") / "obuntu"

    @property
    def runtime(self) -> pathlib.Path:
        return pathlib.Path(self.env.get("XDG_RUNTIME_DIR") or self.tmp_dir)

    # --- commands -----------------------------------------------------------------
    def run(self, argv: list[str], timeout: float | None = None) -> Result:
        return self.runner(list(argv), timeout if timeout is not None else self.read_timeout)

    def out(self, argv: list[str], timeout: float | None = None) -> str:
        r = self.run(argv, timeout)
        if r.rc != 0:
            raise Unavailable(f"{argv[0]} failed: {(r.err or r.out).strip()[:100] or f'exit {r.rc}'}")
        return r.out

    def change(self, argv: list[str], timeout: float | None = None) -> str:
        """Run a CLI that changes something. Raises SetFailed with its message on failure."""
        try:
            r = self.runner(list(argv), timeout if timeout is not None else self.set_timeout)
        except Unavailable as e:
            raise SetFailed(str(e)) from None
        if r.rc != 0:
            raise SetFailed(f"{argv[0]} said: {(r.err or r.out).strip()[:160] or f'exit {r.rc}'}")
        return r.out

    def memo(self, key: str, fn: Callable[[], Any]) -> Any:
        with self._guard:
            lock = self._locks.setdefault(key, threading.Lock())
        with lock:
            if key not in self._memo:
                try:
                    self._memo[key] = (True, fn())
                except Exception as e:  # remember failures too: one timeout, not five
                    self._memo[key] = (False, e)
            ok, val = self._memo[key]
        if not ok:
            raise val
        return val

    def fresh(self) -> None:
        with self._guard:
            self._memo.clear()

    # --- files --------------------------------------------------------------------
    @staticmethod
    def read_json(path: pathlib.Path) -> Any:
        try:
            return json.loads(path.read_text())
        except (OSError, ValueError):
            return None

    @staticmethod
    def read_text(path: pathlib.Path) -> str | None:
        try:
            return path.read_text().strip()
        except OSError:
            return None


# ---------------------------------------------------------------------------
# Capabilities
# ---------------------------------------------------------------------------

@dataclasses.dataclass
class Reading:
    """A value plus read-only facts about it (e.g. the keyboard backlight's maximum level)."""
    value: Any
    meta: dict[str, Any] = dataclasses.field(default_factory=dict)


@dataclasses.dataclass
class Capability:
    id: str
    description: str
    schema: dict[str, Any]
    get: Callable[[Ctx], Any]
    set: Callable[[Ctx, Any], None] | None = None
    safety: str = SAFE
    safety_for: Callable[[Any, Any], str] | None = None      # (wanted, before) -> safe | confirm
    coerce: Callable[[Ctx, Any, Any], Any] | None = None     # (ctx, raw, before) -> wanted
    matches: Callable[[Any, Any, Any], bool] | None = None   # (after, wanted, before) -> bool
    redact: Callable[[Any], Any] | None = None               # strips personal names
    settle: float = 2.0                                      # how long verify keeps polling
    snapshot: bool = True                                    # part of the default snapshot

    @property
    def settable(self) -> bool:
        return self.set is not None

    def describe(self) -> dict[str, Any]:
        return {"id": self.id, "description": self.description, "schema": self.schema,
                "settable": self.settable, "safety": self.safety if self.settable else "read-only",
                "names_redacted_by_default": self.redact is not None}


REGISTRY: dict[str, Capability] = {}
ALIASES = {"night_light": "display.night_light", "nightlight": "display.night_light",
           "wallpaper": "appearance.wallpaper", "theme": "appearance.theme", "dark_mode": "appearance.mode",
           "volume": "audio.volume", "mute": "audio.mute", "brightness": "display.brightness",
           "dnd": "notifications.dnd", "do_not_disturb": "notifications.dnd",
           "layout": "windows.layout", "window_layout": "windows.layout"}


def register(cap: Capability) -> Capability:
    REGISTRY[cap.id] = cap
    return cap


def resolve_id(cap_id: str) -> str:
    c = (cap_id or "").strip()
    return ALIASES.get(c, ALIASES.get(c.lower().replace("-", "_").replace(" ", "_"), c))


def get_capability(cap_id: str) -> Capability | None:
    return REGISTRY.get(resolve_id(cap_id))


# ---------------------------------------------------------------------------
# Value coercion (models send "40%", "on", "dark mode", "+10")
# ---------------------------------------------------------------------------

_TRUE = {"1", "true", "on", "yes", "enable", "enabled", "show", "shown", "y"}
_FALSE = {"0", "false", "off", "no", "disable", "disabled", "hide", "hidden", "n", "none"}


def _coerce_bool(raw: Any, before: Any) -> bool:
    if isinstance(raw, bool):
        return raw
    if isinstance(raw, (int, float)) and raw in (0, 1):
        return bool(raw)
    s = str(raw).strip().lower()
    if s == "toggle":
        if not isinstance(before, bool):
            raise InvalidValue("cannot toggle: current value unknown")
        return not before
    if s in _TRUE:
        return True
    if s in _FALSE:
        return False
    raise InvalidValue(f"expected on/off (true/false), got {raw!r}")


def _coerce_number(raw: Any, before: Any, schema: dict[str, Any], integer: bool) -> float | int:
    step = schema.get("x-step", 10)
    lo, hi = schema.get("minimum"), schema.get("maximum")
    relative = False
    if isinstance(raw, bool):
        raise InvalidValue(f"expected a number, got {raw!r}")
    if isinstance(raw, (int, float)):
        val = float(raw)
    else:
        s = str(raw).strip().lower().rstrip("%").strip()
        if s in ("up", "more", "higher", "louder", "brighter"):
            s = f"+{step}"
        elif s in ("down", "less", "lower", "quieter", "dimmer"):
            s = f"-{step}"
        elif s in ("max", "maximum", "full") and hi is not None:
            s = str(hi)
        elif s in ("min", "minimum") and lo is not None:
            s = str(lo)
        if not re.fullmatch(r"[+-]?\d+(\.\d+)?", s):
            raise InvalidValue(f"expected a number, got {raw!r}")
        relative = s[0] in "+-"
        val = float(s)
    if relative:
        if not isinstance(before, (int, float)) or isinstance(before, bool):
            raise InvalidValue("cannot change relative to an unknown current value")
        val = float(before) + val
        if lo is not None:
            val = max(lo, val)
        if hi is not None:
            val = min(hi, val)
    if (lo is not None and val < lo) or (hi is not None and val > hi):
        raise InvalidValue(f"{raw!r} is out of range ({lo}..{hi})")
    return int(round(val)) if integer else round(val, 3)


def _coerce_enum(raw: Any, schema: dict[str, Any]) -> str:
    s = str(raw).strip().lower()
    aliases = {k.lower(): v for k, v in (schema.get("x-aliases") or {}).items()}
    s = aliases.get(s, s)
    for opt in schema.get("enum", []):
        if s == str(opt).lower():
            return opt
    raise InvalidValue(f"expected one of {', '.join(map(str, schema.get('enum', [])))}, got {raw!r}")


def _coerce_string(raw: Any) -> str:
    if isinstance(raw, (dict, list)):
        raise InvalidValue("expected text")
    s = str(raw).strip()
    if "\n" in s or "\r" in s or len(s) > 300:
        raise InvalidValue("text must be one short line")
    return s


def coerce_value(cap: Capability, ctx: Ctx, raw: Any, before: Any) -> Any:
    if cap.coerce is not None:
        return cap.coerce(ctx, raw, before)
    t = cap.schema.get("type")
    if t == "boolean":
        return _coerce_bool(raw, before)
    if t in ("integer", "number"):
        return _coerce_number(raw, before, cap.schema, t == "integer")
    if "enum" in cap.schema:
        if str(raw).strip().lower() == "toggle" and cap.schema.get("x-toggle"):
            a, b = cap.schema["x-toggle"]
            return b if before == a else a
        return _coerce_enum(raw, cap.schema)
    if t == "string":
        return _coerce_string(raw)
    raise InvalidValue(f"{cap.id} cannot be set from {raw!r}")


def _default_matches(cap: Capability, after: Any, want: Any) -> bool:
    if cap.schema.get("type") in ("integer", "number") and isinstance(after, (int, float)) and isinstance(want, (int, float)):
        return abs(float(after) - float(want)) <= float(cap.schema.get("x-tolerance", 0))
    return after == want


# ---------------------------------------------------------------------------
# Shared readers
# ---------------------------------------------------------------------------

def _hypr_json(ctx: Ctx, what: str) -> Any:
    def load() -> Any:
        if not ctx.env.get("HYPRLAND_INSTANCE_SIGNATURE"):
            raise Unavailable("not running inside a Hyprland session")
        try:
            return json.loads(ctx.out(["hyprctl", "-j", what]) or "null")
        except ValueError:
            raise Unavailable("hyprctl returned no JSON") from None
    return ctx.memo(f"hypr:{what}", load)


def _clients(ctx: Ctx) -> list[dict[str, Any]]:
    data = _hypr_json(ctx, "clients")
    return [c for c in data if isinstance(c, dict) and c.get("mapped", True) and not c.get("hidden", False)] \
        if isinstance(data, list) else []


def _wpctl(ctx: Ctx, node: str) -> tuple[int, bool]:
    def load() -> tuple[int, bool]:
        out = ctx.out(["wpctl", "get-volume", node])
        m = re.search(r"Volume:\s*([0-9.]+)", out)
        if not m:
            raise Unavailable("no audio device")
        return int(round(float(m.group(1)) * 100)), "MUTED" in out
    return ctx.memo(f"wpctl:{node}", load)


def _brightnessctl(ctx: Ctx, sel: list[str], what: str) -> list[str]:
    def load() -> list[str]:
        r = ctx.run(["brightnessctl", "-m", *sel])
        line = (r.out or "").strip().splitlines()
        if r.rc != 0 or not line:
            raise Unavailable(f"no {what} found")
        f = line[0].split(",")
        if len(f) < 5:
            raise Unavailable(f"unexpected brightnessctl output for {what}")
        return f
    return ctx.memo(f"bctl:{' '.join(sel)}", load)


def _nm_active(ctx: Ctx) -> list[tuple[str, str]]:
    """Active NetworkManager connections as (type, name). Names are personal: redact on output."""
    def load() -> list[tuple[str, str]]:
        out = ctx.out(["nmcli", "-t", "-f", "TYPE,NAME", "connection", "show", "--active"])
        rows = []
        for ln in out.splitlines():
            if not ln.strip():
                continue
            typ, _, name = ln.partition(":")
            rows.append((typ.replace("\\:", ":"), name.replace("\\:", ":").replace("\\\\", "\\")))
        return rows
    return ctx.memo("nm:active", load)


def _short_type(t: str) -> str:
    return {"802-11-wireless": "wifi", "802-3-ethernet": "ethernet", "bluetooth": "bluetooth", "vpn": "vpn",
            "wireguard": "wireguard", "gsm": "mobile", "loopback": "loopback", "bridge": "bridge",
            "tun": "tun"}.get(t, t)


def _radios(ctx: Ctx) -> dict[str, bool]:
    def load() -> dict[str, bool]:
        out = ctx.out(["nmcli", "-t", "-f", "WIFI-HW,WIFI,WWAN-HW,WWAN", "radio"]).strip()
        f = (out.split(":") + ["", "", "", ""])[:4]
        soft, hard, present = [], [], False
        for p in sorted((ctx.sys_root / "class/rfkill").glob("rfkill*")):
            try:
                if (p / "type").read_text().strip() == "bluetooth":
                    present = True
                    soft.append((p / "soft").read_text().strip() == "1")
                    hard.append((p / "hard").read_text().strip() == "1")
            except OSError:
                pass
        r = {"wifi": f[1] == "enabled", "wifi_hw": f[0] == "enabled", "wwan_present": f[2] not in ("missing", ""),
             "wwan": f[3] == "enabled", "bluetooth_present": present, "bluetooth": present and not any(soft) and not any(hard)}
        # Same definition as obuntu-network radios()
        r["airplane"] = (not r["wifi"]) and (not r["bluetooth"]) and (not r["wwan_present"] or not r["wwan"])
        return r
    return ctx.memo("radios", load)


def _themes(ctx: Ctx) -> dict[str, pathlib.Path]:
    found: dict[str, pathlib.Path] = {}
    for base in (ctx.themes_dir, ctx.obuntu_config / "themes"):
        if base.is_dir():
            for d in sorted(base.iterdir()):
                if (d / "colors.toml").is_file():
                    found[d.name] = d
    return found


def _cli(build: Callable[[Any], list[str]], timeout: float | None = None) -> Callable[[Ctx, Any], None]:
    """A setter that runs one obuntu-* CLI built from the wanted value."""
    def setter(ctx: Ctx, v: Any) -> None:
        ctx.change(build(v), timeout)
    return setter


def _osd(ctx: Ctx, *args: str) -> None:
    if shutil.which("obuntu-osd", path=ctx.env.get("PATH")):
        ctx.spawn(["obuntu-osd", *args])


# ---------------------------------------------------------------------------
# appearance.*
# ---------------------------------------------------------------------------

def _get_theme(ctx: Ctx) -> Reading:
    cur = ctx.read_text(ctx.state / "current-theme")
    if not cur:
        raise Unavailable("no Obuntu theme applied yet")
    return Reading(cur, {"available": sorted(_themes(ctx))})


def _coerce_theme(ctx: Ctx, raw: Any, before: Any) -> str:
    s = _coerce_string(raw)
    themes = _themes(ctx)
    for name in themes:
        if name.lower() == s.lower() or name.lower() == s.lower().replace(" ", "-"):
            return name
    raise InvalidValue(f"no theme called {s!r} (themes: {', '.join(sorted(themes)) or 'none found'})")


register(Capability(
    "appearance.theme", "Colour theme for the whole desktop (bar, dock, windows, terminal, GTK/Qt apps).",
    {"type": "string", "description": "Theme name from meta.available, e.g. tokyo-night"},
    _get_theme, _cli(lambda v: ["obuntu-theme-set", v], 90),
    coerce=_coerce_theme, settle=8.0))


def _get_mode(ctx: Ctx) -> str:
    data = ctx.read_json(ctx.obuntu_config / "current/shell.json")
    if not isinstance(data, dict) or data.get("appearance") not in ("dark", "light"):
        raise Unavailable("no Obuntu theme applied yet")
    return data["appearance"]


register(Capability(
    "appearance.mode", "Dark or light mode (switches to your dark or light theme).",
    {"type": "string", "enum": ["dark", "light"], "x-toggle": ["dark", "light"],
     "x-aliases": {"dark mode": "dark", "light mode": "light", "night": "dark", "day": "light"}},
    _get_mode, _cli(lambda v: ["obuntu-theme-set", "--mode", v], 90), settle=8.0))


def _appearance_prefs(ctx: Ctx) -> dict[str, Any]:
    d = ctx.read_json(ctx.obuntu_config / "appearance.json")
    return d if isinstance(d, dict) else {}


register(Capability(
    "appearance.corners", "Window corners: the theme's default, sharp or rounded.",
    {"type": "string", "enum": ["theme", "sharp", "rounded"], "x-aliases": {"default": "theme", "square": "sharp", "round": "rounded"}},
    lambda ctx: str(_appearance_prefs(ctx).get("corners") or "theme"),
    _cli(lambda v: ["obuntu-toggle", "corners", v, "--quiet"])))


def _get_wallpaper(ctx: Ctx) -> dict[str, Any]:
    p = _appearance_prefs(ctx).get("wallpaper")
    if p:
        return {"source": "custom", "file": pathlib.Path(str(p)).name, "path": str(p)}
    return {"source": "theme", "file": "", "path": ""}


def _coerce_wallpaper(ctx: Ctx, raw: Any, before: Any) -> str:
    s = _coerce_string(raw)
    low = s.lower()
    if low in ("theme", "default", "reset", "theme's"):
        return "theme"
    if low in ("next", "prev", "previous"):
        return "prev" if low.startswith("prev") else "next"
    p = pathlib.Path(os.path.expanduser(s))
    if not p.is_absolute() or not p.is_file():
        raise InvalidValue("wallpaper is 'theme', 'next', 'previous' or the full path of an image file")
    if p.suffix.lower() not in (".png", ".jpg", ".jpeg", ".webp", ".bmp", ".gif", ".jxl", ".avif", ".tif", ".tiff"):
        raise InvalidValue("that file is not an image")
    return str(p)


def _set_wallpaper(ctx: Ctx, v: str) -> None:
    argv = ["obuntu-wallpaper", "theme"] if v == "theme" else (["obuntu-wallpaper", v] if v in ("next", "prev")
                                                               else ["obuntu-wallpaper", "set", v])
    ctx.change(argv, timeout=30)


def _match_wallpaper(after: Any, want: Any, before: Any) -> bool:
    if not isinstance(after, dict):
        return False
    if want == "theme":
        return after.get("source") == "theme"
    if want in ("next", "prev"):
        return after != before
    return after.get("path") == want


def _redact_wallpaper(v: Any) -> Any:
    if isinstance(v, dict) and v.get("source") == "custom":
        return {"source": "custom", "file": HIDDEN}
    return {k: x for k, x in v.items() if k != "path"} if isinstance(v, dict) else v


register(Capability(
    "appearance.wallpaper", "Desktop background: the theme's own, or your pick (also 'next' / 'previous').",
    {"type": "string", "description": "'theme', 'next', 'previous' or an absolute image path"},
    _get_wallpaper, _set_wallpaper, coerce=_coerce_wallpaper, matches=_match_wallpaper,
    redact=_redact_wallpaper, settle=4.0))

# ---------------------------------------------------------------------------
# audio.*
# ---------------------------------------------------------------------------

SINK, SOURCE = "@DEFAULT_AUDIO_SINK@", "@DEFAULT_AUDIO_SOURCE@"


def _set_volume(ctx: Ctx, v: int) -> None:
    ctx.change(["wpctl", "set-volume", "-l", "1.0", SINK, f"{v / 100:.2f}"], timeout=5)
    _osd(ctx, "volume")


def _set_mute(ctx: Ctx, node: str, v: bool, osd: str) -> None:
    ctx.change(["wpctl", "set-mute", node, "1" if v else "0"], timeout=5)
    _osd(ctx, osd)


register(Capability(
    "audio.volume", "Speaker / headphone volume in percent (default output).",
    {"type": "integer", "minimum": 0, "maximum": 100, "x-step": 10, "x-tolerance": 1,
     "description": "0-100, or relative like +10 / -10"},
    lambda ctx: _wpctl(ctx, SINK)[0], _set_volume))
register(Capability(
    "audio.mute", "Whether the speakers / headphones are muted.",
    {"type": "boolean"}, lambda ctx: _wpctl(ctx, SINK)[1], lambda ctx, v: _set_mute(ctx, SINK, v, "volume")))
register(Capability(
    "audio.mic_mute", "Whether the microphone is muted.",
    {"type": "boolean"}, lambda ctx: _wpctl(ctx, SOURCE)[1], lambda ctx, v: _set_mute(ctx, SOURCE, v, "mic")))

# ---------------------------------------------------------------------------
# display.* / keyboard.backlight
# ---------------------------------------------------------------------------


def _get_brightness(ctx: Ctx) -> int:
    f = _brightnessctl(ctx, ["-c", "backlight"], "built-in screen backlight")
    return int(f[3].rstrip("%"))


def _set_brightness(ctx: Ctx, v: int) -> None:
    # Same command and 5% floor as the Quick panel's slider (never fully black).
    ctx.change(["brightnessctl", "-q", "-c", "backlight", "set", f"{max(5, v)}%"], timeout=5)
    _osd(ctx, "brightness")


register(Capability(
    "display.brightness", "Built-in screen brightness in percent.",
    {"type": "integer", "minimum": 5, "maximum": 100, "x-step": 10, "x-tolerance": 1,
     "description": "5-100, or relative like +10 / -10"},
    _get_brightness, _set_brightness))

KBD = ["-d", "*kbd_backlight*"]


def _get_kbd(ctx: Ctx) -> Reading:
    f = _brightnessctl(ctx, KBD, "keyboard backlight")
    return Reading(int(f[2]), {"max": int(f[4])})


def _coerce_kbd(ctx: Ctx, raw: Any, before: Any) -> int:
    hi = _get_kbd(ctx).meta["max"]
    b = before.value if isinstance(before, Reading) else before
    return int(_coerce_number(raw, b, {"minimum": 0, "maximum": hi, "x-step": 1}, True))


def _set_kbd(ctx: Ctx, v: int) -> None:
    ctx.change(["brightnessctl", "-q", *KBD, "set", str(v)], timeout=5)
    _osd(ctx, "kbd")


register(Capability(
    "keyboard.backlight", "Keyboard backlight level (0 = off, up to meta.max).",
    {"type": "integer", "minimum": 0, "description": "0..max level, or +1 / -1"},
    _get_kbd, _set_kbd, coerce=_coerce_kbd))


def _get_night_light(ctx: Ctx) -> bool:
    # Same check as the Quick panel: is one of the colour-temperature tools running for this user?
    r = ctx.run(["pgrep", "-u", str(os.getuid()), "-x", "wlsunset|hyprsunset|gammastep"])
    if r.rc not in (0, 1):
        raise Unavailable("pgrep failed")
    return r.rc == 0


def _set_night_light(ctx: Ctx, v: bool) -> None:
    if _get_night_light(ctx) != v:  # obuntu-toggle only toggles
        ctx.change(["obuntu-toggle", "nightlight"], timeout=10)


register(Capability(
    "display.night_light", "Night light (warm 4000K screen colour).",
    {"type": "boolean"}, _get_night_light, _set_night_light, settle=3.0))


def _monitors(ctx: Ctx) -> list[dict[str, Any]]:
    data = _hypr_json(ctx, "monitors")
    return [m for m in data if isinstance(m, dict)] if isinstance(data, list) else []


def _get_monitors(ctx: Ctx) -> list[dict[str, Any]]:
    out = []
    for m in _monitors(ctx):
        out.append({"name": m.get("name", ""), "width": m.get("width"), "height": m.get("height"),
                    "refresh": round(float(m.get("refreshRate") or 0), 2), "scale": round(float(m.get("scale") or 1), 3),
                    "focused": bool(m.get("focused")), "builtin": str(m.get("name", "")).startswith(("eDP", "LVDS", "DSI")),
                    "label": " ".join(x for x in (m.get("make"), m.get("model")) if x) or m.get("description") or ""})
    if not out:
        raise Unavailable("no screens reported")
    return out


def _redact_monitors(v: Any) -> Any:
    return [{**m, "label": HIDDEN if m.get("label") else ""} for m in v] if isinstance(v, list) else v


register(Capability(
    "display.monitors", "Connected screens: connector, resolution, refresh rate, scale, which is focused.",
    {"type": "array"}, _get_monitors, redact=_redact_monitors))


def _focused_monitor(ctx: Ctx) -> dict[str, Any]:
    mons = _monitors(ctx)
    m = next((m for m in mons if m.get("focused")), mons[0] if mons else None)
    if not m:
        raise Unavailable("no screens reported")
    return m


def _set_scale(ctx: Ctx, v: float) -> None:
    ctx.change(["obuntu-display", "set", str(_focused_monitor(ctx)["name"]), "--scale", f"{v:g}"], timeout=15)


register(Capability(
    "display.scale", "Scale (zoom) of the focused screen: 1 = 100%, 1.5 = 150%. Makes everything bigger or smaller.",
    {"type": "number", "minimum": 0.5, "maximum": 3, "x-step": 0.25, "x-tolerance": 0.01},
    lambda ctx: round(float(_focused_monitor(ctx).get("scale") or 1), 3), _set_scale, safety=CONFIRM, settle=3.0))

# ---------------------------------------------------------------------------
# notifications / dock / bar / titlebars / screensaver
# ---------------------------------------------------------------------------


def _get_dnd(ctx: Ctx) -> bool:
    return "do-not-disturb" in ctx.out(["makoctl", "mode"]).split()


register(Capability(
    "notifications.dnd", "Do not disturb: hide notification pop-ups (history still collects them).",
    {"type": "boolean"}, _get_dnd,
    _cli(lambda v: ["obuntu-notify-ctl", "dnd", "on" if v else "off"], 6)))

DOCK_DEFAULTS = {"size": "small", "autohide": "off", "previews": "on"}   # obuntu-dock DEFAULTS


def _dock(ctx: Ctx) -> dict[str, Any]:
    d = ctx.read_json(ctx.obuntu_config / "dock-settings.json")
    return {**DOCK_DEFAULTS, **(d if isinstance(d, dict) else {})}


register(Capability(
    "dock.size", "Dock icon size.", {"type": "string", "enum": ["small", "medium", "large"],
                                     "x-aliases": {"big": "large", "normal": "medium"}},
    lambda ctx: _dock(ctx)["size"], _cli(lambda v: ["obuntu-dock", "set", "size", v])))
register(Capability(
    "dock.autohide", "Dock auto-hide: off, on, or smart (hide while windows are open).",
    {"type": "string", "enum": ["off", "on", "smart"], "x-toggle": ["off", "on"],
     "x-aliases": {"true": "on", "false": "off", "yes": "on", "no": "off"}},
    lambda ctx: _dock(ctx)["autohide"], _cli(lambda v: ["obuntu-dock", "set", "autohide", v])))
register(Capability(
    "dock.previews", "Dock window previews: hover a running app for live thumbnails of its windows (off = titles only).",
    {"type": "string", "enum": ["on", "off"], "x-toggle": ["off", "on"],
     "x-aliases": {"true": "on", "false": "off", "yes": "on", "no": "off"}},
    lambda ctx: _dock(ctx)["previews"], _cli(lambda v: ["obuntu-dock", "set", "previews", v])))


def _dock_visible(ctx: Ctx) -> bool:
    return (ctx.read_text(ctx.obuntu_config / "dock-hidden") or "0") != "1"   # Dock.qml / obuntu-toggle dock


def _set_dock_visible(ctx: Ctx, v: bool) -> None:
    if _dock_visible(ctx) != v:
        ctx.change(["obuntu-toggle", "dock"])


register(Capability("dock.visible", "Whether the dock is shown at all.", {"type": "boolean"}, _dock_visible, _set_dock_visible))

# Same keys, defaults and choices as obuntu-bar (TopBar.qml reads ~/.config/obuntu/bar.json live)
BAR_DEFAULTS: dict[str, Any] = {"visible": True, "autohide": False, "clock": "24h", "seconds": False, "date": "long",
                                "battery_pct": True, "world_tz": "", "notifications": True}
BAR_SCHEMAS: dict[str, tuple[dict[str, Any], str]] = {
    "visible": ({"type": "boolean"}, "Whether the top bar is shown."),
    "autohide": ({"type": "boolean"}, "Hide the top bar until the mouse touches the top edge."),
    "clock": ({"type": "string", "enum": ["24h", "12h"], "x-toggle": ["24h", "12h"],
               "x-aliases": {"24": "24h", "12": "12h", "24-hour": "24h", "12-hour": "12h"}}, "Clock format."),
    "seconds": ({"type": "boolean"}, "Show seconds on the clock."),
    "date": ({"type": "string", "enum": ["long", "short", "off"]}, "Date next to the clock: 'Mon 15 Dec', 'Mon 15' or hidden."),
    "battery_pct": ({"type": "boolean"}, "Battery percentage next to the battery icon."),
    "world_tz": ({"type": "string", "description": "Area/City time zone, or '' for none"},
                 "Second (world) clock time zone, e.g. America/New_York; '' turns it off."),
    "notifications": ({"type": "boolean"}, "Bell icon for the notification history."),
}


def _bar(ctx: Ctx) -> dict[str, Any]:
    d = ctx.read_json(ctx.obuntu_config / "bar.json")
    return {**BAR_DEFAULTS, **{k: v for k, v in (d if isinstance(d, dict) else {}).items() if k in BAR_DEFAULTS}}


def _bar_cap(key: str) -> None:
    schema, desc = BAR_SCHEMAS[key]

    def setter(ctx: Ctx, v: Any) -> None:
        val = ("true" if v else "false") if isinstance(v, bool) else str(v)
        ctx.change(["obuntu-bar", "set", key, val] if val else ["obuntu-bar", "set", key])

    def coerce(ctx: Ctx, raw: Any, before: Any) -> Any:
        s = _coerce_string(raw)
        if s.lower() in ("", "off", "none"):
            return ""
        if not re.fullmatch(r"[A-Za-z0-9_+-]+(/[A-Za-z0-9_+-]+){1,2}", s) or not (pathlib.Path("/usr/share/zoneinfo") / s).is_file():
            raise InvalidValue(f"unknown time zone {s!r} (e.g. Europe/London)")
        return s

    register(Capability(f"bar.{key}", desc, schema, lambda ctx: _bar(ctx)[key], setter,
                        coerce=coerce if key == "world_tz" else None))


for _k in BAR_SCHEMAS:
    _bar_cap(_k)

TITLEBAR_DEFAULTS = {"enabled": True}  # obuntu-titlebars settings_json()


def _titlebars(ctx: Ctx) -> bool:
    d = ctx.read_json(ctx.obuntu_config / "titlebars.json")
    v = (d if isinstance(d, dict) else {}).get("enabled", TITLEBAR_DEFAULTS["enabled"])
    return v if isinstance(v, bool) else str(v).lower() in ("true", "on", "1")


register(Capability(
    "titlebars.enabled", "Window title bars (drag to move, buttons to close / maximise).",
    {"type": "boolean"}, _titlebars,
    _cli(lambda v: ["obuntu-titlebars", "on" if v else "off"], 10)))


def _screensaver(ctx: Ctx) -> bool:
    d = ctx.read_json(ctx.obuntu_config / "screensaver.json")
    return bool((d if isinstance(d, dict) else {}).get("enabled", False))   # obuntu-screensaver: off by default


register(Capability(
    "screensaver.enabled", "Idle screensaver before the screen locks.", {"type": "boolean"}, _screensaver,
    _cli(lambda v: ["obuntu-screensaver", "on" if v else "off"])))

# ---------------------------------------------------------------------------
# windows / workspaces / apps
# ---------------------------------------------------------------------------


def _win(c: dict[str, Any]) -> dict[str, Any]:
    ws = c.get("workspace") or {}
    return {"class": c.get("class") or c.get("initialClass") or "", "title": c.get("title", ""),
            "workspace": ws.get("name") or ws.get("id"), "floating": bool(c.get("floating")),
            "fullscreen": bool(c.get("fullscreen")), "focused": c.get("focusHistoryID") == 0}


def _redact_titles(v: Any) -> Any:
    if isinstance(v, list):
        return [{**w, "title": HIDDEN if w.get("title") else ""} for w in v]
    if isinstance(v, dict):
        return {**v, "title": HIDDEN if v.get("title") else ""}
    return v


register(Capability(
    "windows.list", "Open windows: app class, workspace, floating/fullscreen, which one is focused.",
    {"type": "array"}, lambda ctx: [_win(c) for c in _clients(ctx)], redact=_redact_titles))


def _focused(ctx: Ctx) -> dict[str, Any]:
    aw = _hypr_json(ctx, "activewindow")
    if not isinstance(aw, dict) or not aw.get("address"):
        return {}
    return {**_win(aw), "focused": True}


register(Capability(
    "windows.focused", "The focused window ({} when none).", {"type": "object"}, _focused, redact=_redact_titles))


def _window_layout(ctx: Ctx) -> str:
    txt = ctx.read_text(ctx.obuntu_config / "window-layout.conf") or ""
    m = re.search(r"^\s*#\s*obuntu-layout\s*:\s*([a-zA-Z0-9_-]+)", txt, re.M)
    if m and m.group(1).lower() in ("freedom", "stacked", "tiling", "master"):
        return m.group(1).lower()
    if "obuntu-layout-freedom" in txt:
        return "freedom"
    if re.search(r"^\s*auto_group\s*=\s*(true|yes|on|1)\b", txt, re.M):
        return "stacked"
    if re.search(r"^\s*layout\s*=\s*master\b", txt, re.M):
        return "master"
    return "tiling"


register(Capability(
    "windows.layout", "Window layout mode: freedom (floating overlays), stacked (tabbed), tiling (splits) or master.",
    {"type": "string", "enum": ["freedom", "stacked", "tiling", "master"],
     "x-aliases": {"floating": "freedom", "float": "freedom", "overlay": "freedom",
                   "tabbed": "stacked", "tabs": "stacked", "stack": "stacked",
                   "dwindle": "tiling", "tile": "tiling", "splits": "tiling"}},
    _window_layout, _cli(lambda v: ["obuntu-window", "layout", v, "--quiet"], 10), settle=3.0))


def _active_ws(ctx: Ctx) -> int:
    ws = _hypr_json(ctx, "activeworkspace")
    if not isinstance(ws, dict) or "id" not in ws:
        raise Unavailable("no active workspace")
    return int(ws["id"])


register(Capability(
    "workspace.active", "The workspace (virtual desktop) being shown on the focused screen.",
    {"type": "integer", "minimum": 1, "maximum": 99, "x-step": 1},
    _active_ws, _cli(lambda v: ["hyprctl", "dispatch", "workspace", str(v)], 3),
    settle=1.5))


def _workspaces(ctx: Ctx) -> list[dict[str, Any]]:
    data = _hypr_json(ctx, "workspaces")
    rows = [{"id": w.get("id"), "windows": w.get("windows", 0), "monitor": w.get("monitor", "")}
            for w in (data if isinstance(data, list) else []) if isinstance(w, dict) and int(w.get("id", 0) or 0) > 0]
    return sorted(rows, key=lambda w: w["id"])


register(Capability("workspace.list", "Workspaces in use and how many windows each has.", {"type": "array"}, _workspaces))


def _running(ctx: Ctx) -> list[str]:
    seen: list[str] = []
    for c in _clients(ctx):
        cls = str(c.get("class") or c.get("initialClass") or "")
        if cls and cls not in seen:
            seen.append(cls)
    return seen


register(Capability("apps.running", "Apps with an open window (window classes).", {"type": "array"}, _running))


def _installed(ctx: Ctx) -> list[dict[str, str]]:
    try:
        from computer.apps import scan_apps  # type: ignore  (obuntu-ai; cached inventory)
        apps = scan_apps()
        return [{"id": a.id, "name": a.name} for a in apps]
    except ImportError:
        pass
    out: dict[str, str] = {}
    dirs = [ctx.home / ".local/share/applications"] + [pathlib.Path(d) / "applications" for d in
                                                       (ctx.env.get("XDG_DATA_DIRS") or "/usr/local/share:/usr/share").split(":") if d]
    for d in dirs:
        for f in sorted(d.glob("*.desktop")) if d.is_dir() else []:
            if f.name in out:
                continue
            try:
                txt = f.read_text(errors="ignore")
            except OSError:
                continue
            if re.search(r"^NoDisplay\s*=\s*true", txt, re.M | re.I) or re.search(r"^Hidden\s*=\s*true", txt, re.M | re.I):
                continue
            m = re.search(r"^Name\s*=\s*(.+)$", txt, re.M)
            out[f.name] = m.group(1).strip() if m else f.stem
    return [{"id": k, "name": v} for k, v in sorted(out.items(), key=lambda kv: kv[1].lower())]


register(Capability("apps.installed", "Installed apps (desktop entry id and name).", {"type": "array"}, _installed,
                    snapshot=False))

# Same kinds and mime types as obuntu-default-apps (KEY_MIME); terminal has no mime type.
DEFAULT_KINDS = {"browser": "x-scheme-handler/https", "terminal": "", "files": "inode/directory", "editor": "text/plain"}


def _mimeapps_default(ctx: Ctx, mime: str) -> str:
    """What `xdg-mime query default` answers, read straight from the mimeapps.list files (xdg-mime
    is a slow shell script). Empty when no file names a default."""
    files = [ctx.config / "mimeapps.list"]
    files += [pathlib.Path(d) / "mimeapps.list" for d in (ctx.env.get("XDG_CONFIG_DIRS") or "/etc/xdg").split(":") if d]
    data_dirs = [pathlib.Path(ctx.env.get("XDG_DATA_HOME") or ctx.home / ".local/share")]
    data_dirs += [pathlib.Path(d) for d in (ctx.env.get("XDG_DATA_DIRS") or "/usr/local/share:/usr/share").split(":") if d]
    files += [d / "applications" / n for d in data_dirs for n in ("mimeapps.list", "defaults.list")]
    for f in files:
        txt = ctx.read_text(f)
        if not txt:
            continue
        section = ""
        for ln in txt.splitlines():
            ln = ln.strip()
            if ln.startswith("["):
                section = ln
            elif section == "[Default Applications]" and ln.partition("=")[0].strip() == mime:
                first = next((x.strip() for x in ln.partition("=")[2].split(";") if x.strip()), "")
                if first:
                    return first
    return ""


# Terminals Obuntu opens, best first: obuntu-launch starts Ghostty for a plain window and foot (a
# hidden helper) only when Ghostty is missing. With no saved choice, the first one installed is the
# effective default, so a fresh account reads as Ghostty.
TERMINAL_FALLBACKS = [("com.mitchellh.ghostty.desktop", "ghostty"), ("foot.desktop", "foot")]


def _effective_terminal(ctx: Ctx) -> str:
    for did, binary in TERMINAL_FALLBACKS:
        if shutil.which(binary, path=ctx.env.get("PATH")):
            return did
    return ""


def _default_app(kind: str) -> Callable[[Ctx], str]:
    def get(ctx: Ctx) -> str:
        mime = DEFAULT_KINDS[kind]
        if mime:
            v = _mimeapps_default(ctx, mime) or ctx.out(["xdg-mime", "query", "default", mime]).strip()
            if v:
                return v
        d = ctx.read_json(ctx.obuntu_config / "defaults.json")
        v = (d if isinstance(d, dict) else {}).get(kind, "")
        if not v and kind == "terminal":
            v = _effective_terminal(ctx)
        if not v:
            raise Unavailable(f"no default {kind} chosen")
        return str(v)
    return get


def _coerce_desktop_id(ctx: Ctx, raw: Any, before: Any) -> str:
    s = _coerce_string(raw)
    s = s if s.endswith(".desktop") else s + ".desktop"
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._+-]*\.desktop", s):
        raise InvalidValue("expected a desktop entry id like firefox.desktop (see apps.installed)")
    return s


for _kind in DEFAULT_KINDS:
    register(Capability(
        f"apps.default_{_kind}", f"Default {_kind} app (desktop entry id, e.g. firefox.desktop).",
        {"type": "string", "description": "desktop entry id from apps.installed"}, _default_app(_kind),
        (lambda k: _cli(lambda v: ["obuntu-default-apps", "set", k, v], 20))(_kind),
        coerce=_coerce_desktop_id, settle=3.0))

# ---------------------------------------------------------------------------
# network.*  (state only by default; names are personal and hidden)
# ---------------------------------------------------------------------------


def _net_status(ctx: Ctx) -> dict[str, Any]:
    conn = ctx.out(["nmcli", "-t", "-f", "CONNECTIVITY", "general"]).strip() or "unknown"
    rows = [{"type": _short_type(t), "name": n} for t, n in _nm_active(ctx) if t != "loopback"]
    return {"connectivity": conn, "connections": rows}


def _redact_net(v: Any) -> Any:
    if isinstance(v, dict) and isinstance(v.get("connections"), list):
        return {**v, "connections": [{**c, "name": HIDDEN} for c in v["connections"]]}
    return v


register(Capability(
    "network.status", "Internet connectivity and the active connections (type; names only for local callers).",
    {"type": "object"}, _net_status, redact=_redact_net))


def _radio_cap(key: str, desc: str, radio: str, confirm_when: bool) -> None:
    def get(ctx: Ctx) -> bool:
        r = _radios(ctx)
        if key == "bluetooth" and not r["bluetooth_present"]:
            raise Unavailable("no Bluetooth adapter")
        return bool(r[key])

    def setter(ctx: Ctx, v: bool) -> None:
        ctx.change(["obuntu-network", "radio", radio, "on" if v else "off"], timeout=20)

    register(Capability(f"network.{key}", desc, {"type": "boolean"}, get, setter, safety=CONFIRM,
                        safety_for=lambda want, before: CONFIRM if want == confirm_when else SAFE, settle=5.0))


_radio_cap("wifi", "Wi-Fi radio on/off (turning it off can cut the connection: needs approval).", "wifi", False)
_radio_cap("bluetooth", "Bluetooth on/off (turning it off can drop a wireless keyboard or mouse: needs approval).",
           "bluetooth", False)
_radio_cap("airplane", "Airplane mode: every radio off (turning it on needs approval).", "airplane", True)


def _vpns(ctx: Ctx) -> dict[str, Any]:
    names = [n for t, n in _nm_active(ctx) if t in ("vpn", "wireguard")]
    return {"connected": bool(names), "count": len(names), "active": names}


def _coerce_vpn(ctx: Ctx, raw: Any, before: Any) -> Any:
    if isinstance(raw, bool) and raw is False:
        return False
    s = _coerce_string(raw)
    if s.lower() in _FALSE or s.lower() in ("disconnect", "down"):
        return False
    out = ctx.out(["nmcli", "-t", "-f", "TYPE,NAME", "connection", "show"], timeout=3)
    known = [ln.partition(":")[2].replace("\\:", ":") for ln in out.splitlines()
             if ln.partition(":")[0] in ("vpn", "wireguard")]
    hit = next((k for k in known if k.lower() == s.lower()), None)
    if not hit:
        raise InvalidValue("no saved VPN with that name (local callers: obuntu-state --names network.vpn)")
    return hit


def _set_vpn(ctx: Ctx, v: Any) -> None:
    if v is False:
        for name in _vpns(ctx)["active"]:
            ctx.change(["obuntu-vpn", "down", name], timeout=30)
    else:
        ctx.change(["obuntu-vpn", "up", v], timeout=90)


def _match_vpn(after: Any, want: Any, before: Any) -> bool:
    if not isinstance(after, dict):
        return False
    return (not after.get("connected")) if want is False else want in after.get("active", [])


register(Capability(
    "network.vpn", "VPN state. Setting it connects a saved VPN by name or disconnects (false); always needs approval.",
    {"type": ["string", "boolean"], "description": "saved VPN name to connect, or false to disconnect"},
    _vpns, _set_vpn, safety=CONFIRM, coerce=_coerce_vpn, matches=_match_vpn,
    redact=lambda v: {**v, "active": [HIDDEN] * len(v.get("active", []))} if isinstance(v, dict) else v,
    settle=20.0))

# ---------------------------------------------------------------------------
# power.* / input.*
# ---------------------------------------------------------------------------


def _get_profile(ctx: Ctx) -> str:
    # D-Bus property first (~10 ms); powerprofilesctl (what obuntu-power uses) is a slow Python start.
    for bus, path in (("org.freedesktop.UPower.PowerProfiles", "/org/freedesktop/UPower/PowerProfiles"),
                      ("net.hadess.PowerProfiles", "/net/hadess/PowerProfiles")):
        try:
            r = ctx.run(["busctl", "get-property", bus, path, bus, "ActiveProfile"])
        except Unavailable:
            break
        m = re.fullmatch(r's "([a-z-]+)"', r.out.strip()) if r.rc == 0 else None
        if m:
            return m.group(1)
    v = ctx.out(["powerprofilesctl", "get"]).strip()
    if not v:
        raise Unavailable("power-profiles-daemon is not running")
    return v


register(Capability(
    "power.profile", "Power profile: power-saver, balanced or performance.",
    {"type": "string", "enum": ["power-saver", "balanced", "performance"],
     "x-aliases": {"saver": "power-saver", "battery saver": "power-saver", "power saver": "power-saver",
                   "quiet": "power-saver", "eco": "power-saver", "hyper": "performance", "max": "performance",
                   "fast": "performance"}},
    _get_profile, _cli(lambda v: ["obuntu-power", "set", v], 10), settle=3.0))


def _battery(ctx: Ctx) -> dict[str, Any]:
    for b in sorted((ctx.sys_root / "class/power_supply").glob("BAT*")):
        cap = Ctx.read_text(b / "capacity")
        if cap and cap.isdigit():
            return {"percent": int(cap), "status": (Ctx.read_text(b / "status") or "Unknown").lower()}
    raise Unavailable("no battery (desktop on mains power)")


register(Capability("power.battery", "Battery charge in percent and whether it is charging.", {"type": "object"}, _battery))


def _keep_awake(ctx: Ctx) -> bool:
    return (ctx.tmp_dir / "obuntu-awake.force").exists()   # obuntu-awake FORCE_FILE


register(Capability(
    "power.keep_awake", "Keep the computer awake (no idle sleep; the screen still locks).", {"type": "boolean"},
    _keep_awake, _cli(lambda v: ["obuntu-awake", "force", "on" if v else "off"], 10)))


def _touchpad(ctx: Ctx) -> bool:
    data = _hypr_json(ctx, "devices")
    mice = (data or {}).get("mice", []) if isinstance(data, dict) else []
    if not any(re.search(r"touchpad|trackpad|synaptics|glidepoint", str(m.get("name", "")), re.I) for m in mice):
        raise Unavailable("no touchpad")
    return not (ctx.runtime / "obuntu-input/touchpad-off").exists()   # obuntu-input's flag


register(Capability(
    "input.touchpad", "Touchpad on/off (turning it off needs approval: you might have no other pointer).",
    {"type": "boolean"}, _touchpad,
    _cli(lambda v: ["obuntu-input", "touchpad", "on" if v else "off"], 10),
    safety=CONFIRM, safety_for=lambda want, before: CONFIRM if want is False else SAFE))


# ---------------------------------------------------------------------------
# Reading
# ---------------------------------------------------------------------------

def _value_of(v: Any) -> Any:
    return v.value if isinstance(v, Reading) else v


def _output(cap: Capability, v: Any, include_names: bool) -> Any:
    v = _value_of(v)
    return v if include_names or cap.redact is None else cap.redact(v)


def _entry(cap: Capability, ctx: Ctx, include_names: bool) -> dict[str, Any]:
    t0 = time.monotonic()
    try:
        raw = cap.get(ctx)
    except Unavailable as e:
        return {"available": False, "reason": str(e) or "unavailable", "ms": int((time.monotonic() - t0) * 1000)}
    except Exception as e:  # a broken reader must never break the snapshot
        return {"available": False, "reason": f"{type(e).__name__}: {str(e)[:80]}", "ms": int((time.monotonic() - t0) * 1000)}
    out: dict[str, Any] = {"available": True, "value": _output(cap, raw, include_names)}
    if isinstance(raw, Reading) and raw.meta:
        out["meta"] = raw.meta
    out["ms"] = int((time.monotonic() - t0) * 1000)
    return out


def expand_ids(ids: list[str] | None) -> list[str]:
    if not ids:
        return [c.id for c in REGISTRY.values() if c.snapshot]
    out: list[str] = []
    for i in ids:
        i = (i or "").strip()
        if i.endswith(".*") or i.endswith("."):
            pre = i.rstrip("*")
            out += [c for c in REGISTRY if c.startswith(pre)]
        else:
            out.append(resolve_id(i))
    return list(dict.fromkeys(out))


def snapshot(ids: list[str] | None = None, *, include_names: bool = False, ctx: Ctx | None = None,
             deadline: float = SNAPSHOT_DEADLINE) -> dict[str, Any]:
    """Read many capabilities at once (in parallel). Returns
    {"capabilities": {id: {"available", "value" | "reason", "ms"}}, "ms": total, "names": include_names}."""
    t0 = time.monotonic()
    ctx = ctx or Ctx(include_names=include_names)
    wanted = expand_ids(ids)
    res: dict[str, Any] = {}
    jobs = []
    for cid in wanted:
        cap = REGISTRY.get(cid)
        if cap is None:
            res[cid] = {"available": False, "reason": "unknown capability (see obuntu-state --list)"}
        else:
            jobs.append(cap)
    if jobs:
        pool = cf.ThreadPoolExecutor(max_workers=min(16, len(jobs)), thread_name_prefix="agent-api")
        futs = {pool.submit(_entry, cap, ctx, include_names): cap.id for cap in jobs}
        done, _pending = cf.wait(futs, timeout=deadline)
        for f, cid in futs.items():
            res[cid] = f.result() if f in done else {"available": False, "reason": "timed out"}
        pool.shutdown(wait=False, cancel_futures=True)
    return {"capabilities": {cid: res[cid] for cid in wanted}, "ms": int((time.monotonic() - t0) * 1000),
            "names": include_names}


def read(cap_id: str, *, include_names: bool = False, ctx: Ctx | None = None) -> dict[str, Any]:
    cid = resolve_id(cap_id)
    return snapshot([cid], include_names=include_names, ctx=ctx)["capabilities"][cid]


# ---------------------------------------------------------------------------
# Changing
# ---------------------------------------------------------------------------

def safety_of(cap_id: str, value: Any = None, *, ctx: Ctx | None = None, before: Any = None) -> tuple[str, str]:
    """(class, reason) for a change, without making it. Unknown / read-only ids are 'confirm'."""
    cap = get_capability(cap_id)
    if cap is None or not cap.settable:
        return CONFIRM, f"Unknown or read-only setting '{cap_id}'"
    if cap.safety_for is None:
        return cap.safety, (f"Changing {cap.id} needs your approval" if cap.safety == CONFIRM else "")
    try:
        want = coerce_value(cap, ctx or Ctx(), value, before)
    except (InvalidValue, Unavailable):
        return cap.safety, f"Changing {cap.id} needs your approval"
    cls = cap.safety_for(want, before)
    return cls, (f"Changing {cap.id} to {want!r} needs your approval" if cls == CONFIRM else "")


def apply(cap_id: str, value: Any, *, approved: bool = False, dry_run: bool = False, include_names: bool = False,
          ctx: Ctx | None = None) -> dict[str, Any]:
    """Change one setting and verify it. Never raises for expected failures.

    Returns {"id", "ok", "value", "before", "after", "verified", "changed", "safety"} plus
    "error" / "needs_approval" / "dry_run" when relevant. Confirm-class changes need approved=True."""
    ctx = ctx or Ctx(include_names=include_names)
    cid = resolve_id(cap_id)
    cap = REGISTRY.get(cid)
    if cap is None:
        return {"id": cid, "ok": False, "verified": False, "error": "unknown capability (see obuntu-state --list)"}
    if not cap.settable:
        return {"id": cid, "ok": False, "verified": False, "error": f"{cid} is read-only"}
    try:
        before_raw = cap.get(ctx)
    except Unavailable as e:
        return {"id": cid, "ok": False, "verified": False, "error": f"unavailable: {e}"}
    before = _value_of(before_raw)
    try:
        want = coerce_value(cap, ctx, value, before)
    except InvalidValue as e:
        return {"id": cid, "ok": False, "verified": False, "error": f"invalid value: {e}",
                "schema": cap.schema}
    except Unavailable as e:
        return {"id": cid, "ok": False, "verified": False, "error": f"unavailable: {e}"}
    safety = cap.safety_for(want, before) if cap.safety_for else cap.safety

    def shown(v: Any) -> Any:
        return _output(cap, v, include_names)

    want_shown = want if include_names or cap.redact is None or not isinstance(want, str) else (
        want if want in ("theme", "next", "prev") else HIDDEN)
    base = {"id": cid, "value": want_shown, "safety": safety, "before": shown(before)}

    def same(after: Any) -> bool:
        return cap.matches(after, want, before) if cap.matches else _default_matches(cap, after, want)

    if safety == CONFIRM and not approved and not dry_run:
        return {**base, "ok": False, "verified": False, "needs_approval": True,
                "error": f"{cid} is confirm-class: the person must approve this change"}
    if dry_run:
        return {**base, "ok": True, "dry_run": True, "after": shown(before), "verified": False, "changed": False}
    if want not in ("next", "prev") and same(before):
        return {**base, "ok": True, "after": shown(before), "verified": True, "changed": False}
    try:
        cap.set(ctx, want)  # type: ignore[misc]
    except (SetFailed, Unavailable) as e:
        return {**base, "ok": False, "verified": False, "after": shown(before), "error": str(e)}
    deadline = ctx.clock() + cap.settle
    after: Any = None
    verified = False
    while True:
        ctx.fresh()
        try:
            after = _value_of(cap.get(ctx))
            verified = bool(same(after))
        except Unavailable:
            after = None
        if verified or ctx.clock() >= deadline:
            break
        ctx.sleep(POLL_INTERVAL)
    out = {**base, "ok": verified, "after": shown(after), "verified": verified, "changed": after != before}
    if not verified:
        out["error"] = "the change did not show up when read back"
    return out


# ---------------------------------------------------------------------------
# Helpers for Pilot / planner / MCP
# ---------------------------------------------------------------------------

def list_capabilities() -> list[dict[str, Any]]:
    return [c.describe() for c in REGISTRY.values()]


def _hint(cap: Capability) -> str:
    s = cap.schema
    if "enum" in s:
        return "|".join(map(str, s["enum"]))
    if s.get("type") == "boolean":
        return "on|off"
    if s.get("type") in ("integer", "number") and "minimum" in s and "maximum" in s:
        return f"{s['minimum']:g}-{s['maximum']:g}"
    return {"appearance.theme": "theme name", "appearance.wallpaper": "theme|next|previous|/path",
            "network.vpn": "saved VPN name|off", "bar.world_tz": "Area/City|off",
            "keyboard.backlight": "0-max"}.get(cap.id, "desktop id" if cap.id.startswith("apps.default_") else "value")


def catalog_text() -> str:
    """Settable capabilities in one compact line, for model prompts. Same-group ids with the
    same kind of value are folded: bar.{visible,seconds}=on|off."""
    groups: dict[tuple[str, str], list[str]] = {}
    for c in REGISTRY.values():
        if c.settable:
            pre, _, leaf = c.id.rpartition(".")
            ask = "" if c.safety != CONFIRM else ("(may ask user)" if c.safety_for else "(asks user)")
            key = (pre, _hint(c) + ask)
            groups.setdefault(key, []).append(leaf)
    parts = []
    for (pre, hint), leaves in groups.items():
        name = f"{pre}.{leaves[0]}" if len(leaves) == 1 else f"{pre}.{{{','.join(leaves)}}}"
        parts.append(f"{name}={hint}")
    return "; ".join(parts)


STATE_LINE_IDS = ("appearance.theme", "appearance.mode", "audio.volume", "audio.mute", "display.brightness",
                  "notifications.dnd")


def state_line(*, windows: list[dict[str, Any]] | None = None, active_window: dict[str, Any] | None = None,
               ctx: Ctx | None = None, deadline: float = 0.6, limit: int = 400) -> str:
    """Compact "SYSTEM STATE" line (< limit chars) for the observation given to models.
    Window facts come from the caller's hyprctl data when given (no second query)."""
    ids = list(STATE_LINE_IDS)
    if windows is None:
        ids += ["apps.running"]
    if active_window is None:
        ids += ["windows.focused"]
    ids += ["workspace.active"]
    snap = snapshot(ids, ctx=ctx, deadline=deadline)["capabilities"]

    def v(cid: str) -> Any:
        e = snap.get(cid) or {}
        return e.get("value") if e.get("available") else None

    bits = []
    theme, mode = v("appearance.theme"), v("appearance.mode")
    if theme or mode:
        bits.append(f"theme={theme or '?'}" + (f" ({mode})" if mode else ""))
    if v("audio.volume") is not None:
        bits.append(f"volume={v('audio.volume')}%")
    if v("audio.mute") is not None:
        bits.append(f"muted={'yes' if v('audio.mute') else 'no'}")
    if v("display.brightness") is not None:
        bits.append(f"brightness={v('display.brightness')}%")
    if v("notifications.dnd") is not None:
        bits.append(f"dnd={'on' if v('notifications.dnd') else 'off'}")
    if v("workspace.active") is not None:
        bits.append(f"workspace={v('workspace.active')}")
    focused = (active_window or {}).get("class") if active_window is not None else (v("windows.focused") or {}).get("class")
    if focused:
        bits.append(f"focused={focused}")
    if windows is not None:
        running = list(dict.fromkeys(str(w.get("class", "")) for w in windows if w.get("class")))
    else:
        running = v("apps.running") or []
    head = "SYSTEM STATE: " + " | ".join(bits)
    tail = " | change settings with the set action"
    if running:
        apps = ""
        for a in running:
            nxt = (apps + "," if apps else "") + a
            if len(head) + len(" | running=") + len(nxt) + len(tail) > limit:
                break
            apps = nxt
        if apps:
            head += f" | running={apps}"
    return (head + tail)[:limit] if bits or running else ""


_INTENTS: list[tuple[re.Pattern[str], Callable[[re.Match[str]], tuple[str, Any]]]] = [
    (re.compile(r"^(?:switch to |turn on |use |set |enable )?(dark|light) (?:mode|theme)$"), lambda m: ("appearance.mode", m.group(1))),
    (re.compile(r"^(?:set )?(?:the )?volume (?:to |at )?(\d{1,3}) ?%?$"), lambda m: ("audio.volume", int(m.group(1)))),
    (re.compile(r"^(mute|unmute)(?: the)?(?: sound| audio| volume| speakers)?$"), lambda m: ("audio.mute", m.group(1) == "mute")),
    (re.compile(r"^(?:set )?(?:the )?(?:screen )?brightness (?:to |at )?(\d{1,3}) ?%?$"), lambda m: ("display.brightness", int(m.group(1)))),
    (re.compile(r"^(?:turn )?(on|off) (?:do not disturb|dnd)$|^(?:turn )?(?:do not disturb|dnd) (on|off)$"),
     lambda m: ("notifications.dnd", (m.group(1) or m.group(2)) == "on")),
    (re.compile(r"^(?:turn )?(on|off) (?:the )?night ?light$|^(?:turn )?(?:the )?night ?light (on|off)$"),
     lambda m: ("display.night_light", (m.group(1) or m.group(2)) == "on")),
    (re.compile(r"^(?:switch to |use |set )?(power[- ]saver|balanced|performance) (?:mode|profile)$"),
     lambda m: ("power.profile", m.group(1).replace(" ", "-"))),
    (re.compile(r"^(?:go to |switch to )?workspace (\d{1,2})$"), lambda m: ("workspace.active", int(m.group(1)))),
    (re.compile(r"^(?:switch to |use |set )?(freedom|stacked|tiling|master) (?:window )?layout$"),
     lambda m: ("windows.layout", m.group(1))),
]


def match_intent(text: str) -> tuple[str, Any] | None:
    """Deterministic one-setting commands ("dark mode", "volume 40%") -> (capability, value).
    Strict whole-phrase matches only; anything looser goes to the planner / Pilot."""
    t = re.sub(r"\s+", " ", (text or "").strip().lower()).strip(" .!")
    t = re.sub(r"^(?:please |can you |could you )", "", t)
    for pat, fn in _INTENTS:
        m = pat.match(t)
        if m:
            return fn(m)
    return None


def summarize_result(res: dict[str, Any]) -> str:
    """One line for model history / audit: 'audio.volume: 30 -> 40 (verified)'."""
    if res.get("needs_approval"):
        return f"{res.get('id')}: needs the user's approval"
    if res.get("error") and not res.get("ok"):
        return f"{res.get('id')}: not changed ({res['error']})" + (
            f"; before={json.dumps(res.get('before'))[:60]} after={json.dumps(res.get('after'))[:60]}" if "after" in res else "")
    tag = "dry run" if res.get("dry_run") else ("verified" if res.get("verified") else "NOT verified")
    if res.get("changed") is False and res.get("verified"):
        tag = "already set, verified"
    return f"{res.get('id')}: {json.dumps(res.get('before'))[:80]} -> {json.dumps(res.get('after'))[:80]} ({tag})"
