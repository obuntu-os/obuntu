"""Heavy background work that must not cook the laptop.

Obuntu's own heavy jobs (practice VMs in tools/vm, model training in tools/training, local
model servers of obuntu-ai) run inside obuntu-heavy.slice, a systemd user slice with a low
CPU/IO weight, a CPU cap that follows the "Background AI work" setting, nice 19 and idle I/O:

    Light   25% of all cores        Normal  50% of all cores (default)        Full  no cap

and an automatic back-off: when the CPU package stays above 86 °C for 30 s the whole slice is
frozen (systemd's cgroup freezer, the same as SIGSTOP for everything in it) and a notification
says so; below 78 °C it is thawed again. The guard (`obuntu-heavy guard`, obuntu-heavy-guard.service)
always thaws on exit, so nothing stays frozen if it stops.
"""
from __future__ import annotations

import json
import os
import pathlib
import shutil
import subprocess
import time

SLICE = "obuntu-heavy.slice"
LEVELS = {"light": 25, "normal": 50, "full": 100}
DEFAULT_LEVEL = "normal"
LABELS = {"light": "Light", "normal": "Normal", "full": "Full"}
HOT_C, COOL_C, HOLD_S = 86.0, 78.0, 30.0        # below the 88 °C where the CPU slows everything down (cooling.py)


def config_path(env: dict | None = None) -> pathlib.Path:
    e = env if env is not None else os.environ
    base = e.get("XDG_CONFIG_HOME") or str(pathlib.Path(e.get("HOME", "~")).expanduser() / ".config")
    return pathlib.Path(base) / "obuntu" / "background-ai.json"


def get_level(path: pathlib.Path | None = None) -> str:
    try:
        v = json.loads((path or config_path()).read_text()).get("level")
    except (OSError, ValueError, AttributeError):
        v = None
    return v if v in LEVELS else DEFAULT_LEVEL


def set_level(level: str, path: pathlib.Path | None = None) -> str:
    if level not in LEVELS:
        raise ValueError("level must be light, normal or full")
    p = path or config_path()
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(json.dumps({"level": level}) + "\n")
    return level


def quota(level: str, ncpu: int | None = None) -> str:
    """systemd CPUQuota= value: percent of ONE core, so 50% of 8 cores is '400%'. '' = no cap."""
    pct = LEVELS.get(level, LEVELS[DEFAULT_LEVEL])
    if pct >= 100:
        return ""
    n = ncpu or os.cpu_count() or 1
    return "%d%%" % max(5, round(n * pct))


def wrap(cmd: list[str], level: str, ncpu: int | None = None) -> list[str]:
    """`cmd` wrapped so it runs in obuntu-heavy.slice at low priority."""
    q = quota(level, ncpu)
    nice = "10" if level == "full" else "19"
    io = ["ionice", "-c", "2", "-n", "7"] if level == "full" else ["ionice", "-c", "3"]
    argv = ["systemd-run", "--user", "--scope", "--quiet", "--collect", "--slice=" + SLICE,
            "-p", "CPUWeight=10", "-p", "IOWeight=10", "-p", "CPUQuota=" + q]
    return argv + ["--", "nice", "-n", nice, *io, *cmd]


def in_slice(cgroup_text: str) -> bool:
    return SLICE in cgroup_text


def reexec(argv: list[str], env: dict | None = None, cgroup: str | None = None) -> None:
    """Re-run this very command inside the heavy slice (never returns when it does).

    Does nothing when it already runs there, when systemd-run is missing, when there is no
    user session bus, or when OBUNTU_HEAVY=off (a person who wants full speed for one run)."""
    e = env if env is not None else os.environ
    rt = e.get("XDG_RUNTIME_DIR")
    if e.get("OBUNTU_HEAVY") == "off" or not shutil.which("systemd-run") or not rt or not (pathlib.Path(rt) / "bus").exists():
        return
    if cgroup is None:
        try:
            cgroup = pathlib.Path("/proc/self/cgroup").read_text()
        except OSError:
            cgroup = ""
    if in_slice(cgroup):
        return
    level = get_level()
    prepare(level)
    os.environ["OBUNTU_HEAVY"] = "scope"
    w = wrap(argv, level)
    os.execvp(w[0], w)


def prepare(level: str) -> None:
    """Best effort: the slice-wide cap, kept across restarts (all heavy jobs together) and the back-off guard."""
    if os.environ.get("OBUNTU_TESTING"):          # tests never touch the real user manager
        return
    q = quota(level)
    subprocess.run(["systemctl", "--user", "set-property", SLICE, "CPUQuota=" + q],
                   capture_output=True, timeout=10, check=False)
    subprocess.run(["systemctl", "--user", "start", "obuntu-heavy-guard.service"],
                   capture_output=True, timeout=10, check=False)


# ---------------------------------------------------------------- back-off
class Backoff:
    """Pause above `hot` for `hold` seconds, resume below `cool`. Feed it a temperature now and then."""

    def __init__(self, hot: float = HOT_C, cool: float = COOL_C, hold: float = HOLD_S):
        self.hot, self.cool, self.hold = hot, cool, hold
        self.paused = False
        self.since: float | None = None

    def feed(self, temp: float | None, now: float) -> str:
        """'pause', 'resume' or '' (nothing to do). An unknown temperature changes nothing."""
        if temp is None:
            return ""
        if self.paused:
            if temp < self.cool:
                self.paused, self.since = False, None
                return "resume"
            return ""
        if temp > self.hot:
            if self.since is None:
                self.since = now
            if now - self.since >= self.hold:
                self.paused = True
                return "pause"
        else:
            self.since = None
        return ""


def cpu_temp(root: pathlib.Path = pathlib.Path("/")) -> float | None:
    for z in sorted((root / "sys/class/thermal").glob("thermal_zone*")):
        try:
            if (z / "type").read_text().strip() == "x86_pkg_temp":
                return int((z / "temp").read_text()) / 1000.0
        except (OSError, ValueError):
            continue
    return None


def _ctl(*args: str) -> int:
    try:
        return subprocess.run(["systemctl", "--user", *args], capture_output=True, timeout=15).returncode
    except (OSError, subprocess.TimeoutExpired):
        return 1


def _notify(title: str, body: str) -> None:
    if shutil.which("notify-send"):
        subprocess.run(["notify-send", "-a", "Obuntu", "-i", "temperature-warm", title, body],
                       capture_output=True, timeout=10, check=False)


def guard(stop=lambda: False, interval: float = 5.0, read=cpu_temp, clock=time.monotonic,
          freeze=lambda: _ctl("freeze", SLICE), thaw=lambda: _ctl("thaw", SLICE), notify=_notify) -> None:
    """Watch the CPU temperature; freeze the heavy slice when it stays too hot, thaw when it cools."""
    b = Backoff()
    try:
        while not stop():
            act = b.feed(read(), clock())
            if act == "pause":
                freeze()
                notify("Background work paused", "The computer is too hot (over %d °C). Obuntu's heavy "
                       "background work resumes by itself when it cools below %d °C." % (HOT_C, COOL_C))
            elif act == "resume":
                thaw()
                notify("Background work resumed", "The computer has cooled down.")
            time.sleep(interval)
    finally:
        if b.paused:
            thaw()


def status(ncpu: int | None = None) -> dict:
    level = get_level()
    return {"level": level, "label": LABELS[level], "quota": quota(level, ncpu) or "none",
            "levels": [{"id": k, "label": LABELS[k], "percent": v} for k, v in LEVELS.items()]}
