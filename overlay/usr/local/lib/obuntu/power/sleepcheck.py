"""Sleep check: did the laptop really sleep, and what did it cost?

Modern laptops sleep "s2idle": the system stops, and the chip should then drop into its deepest state by itself. One device
that stays awake keeps it out of there, and a night costs half the battery without a word. The kernel says how long the
hardware really slept (suspend_stats/last_hw_sleep), so each sleep is measured: a system-sleep hook notes the battery before
and after. Everything stays on this computer.
"""
from __future__ import annotations

import json
import os
import pathlib
import subprocess
import time
from typing import Any, Callable

STATE = "/var/lib/obuntu/sleep"
KEEP = 60                       # sleeps remembered
SHORT = 10 * 60                 # shorter than this says nothing about depth or battery
DEEP, SHALLOW = 0.80, 0.50      # share of the time the hardware was in its deepest state
DRAIN, HEAVY = 0.8, 1.5         # battery percent an hour: fine below the first, bad above the second


class Env:
    def __init__(self, root: str = "/", wall: Callable[[], float] = time.time,
                 boot: Callable[[], float] = lambda: time.clock_gettime(time.CLOCK_BOOTTIME),
                 run: Callable[..., Any] = subprocess.run) -> None:
        self.root, self.wall, self.boot, self.run = pathlib.Path(root), wall, boot, run

    def path(self, p: str) -> pathlib.Path:
        return self.root / p.lstrip("/")

    def read(self, p: str) -> str:
        try:
            return self.path(p).read_text().strip()
        except OSError:
            return ""

    def num(self, p: str) -> int | None:
        try:
            return int(self.read(p))
        except ValueError:
            return None


def battery(env: Env) -> dict[str, float] | None:
    """All laptop batteries together: {now, full} in Wh. (A mouse or a phone has its own "battery": scope Device.)"""
    now = full = 0.0
    try:
        found = sorted(env.path("/sys/class/power_supply").iterdir())
    except OSError:
        return None
    for d in found:
        p = "/sys/class/power_supply/" + d.name
        if env.read(p + "/type") != "Battery" or env.read(p + "/scope") == "Device":
            continue
        n, f = env.num(p + "/energy_now"), env.num(p + "/energy_full")
        if n is not None and f:
            now, full = now + n / 1e6, full + f / 1e6
            continue
        n, f = env.num(p + "/charge_now"), env.num(p + "/charge_full")
        volt = env.num(p + "/voltage_min_design") or env.num(p + "/voltage_now")
        if n is not None and f and volt:                    # the same voltage before and after: only the charge may count
            now, full = now + n * volt / 1e12, full + f * volt / 1e12
    return {"now": round(now, 3), "full": round(full, 3)} if full else None


def plugged_in(env: Env) -> bool:
    try:
        found = list(env.path("/sys/class/power_supply").iterdir())
    except OSError:
        return False
    return any(env.read(f"/sys/class/power_supply/{d.name}/type") in ("Mains", "USB") and env.read(f"/sys/class/power_supply/{d.name}/online") == "1" for d in found)


def sleep_mode(env: Env) -> str:
    """The kernel's sleep state in use: s2idle, deep (the classic S3) or shallow. "[s2idle] deep" -> s2idle"""
    return next((w.strip("[]") for w in env.read("/sys/power/mem_sleep").split() if w.startswith("[")), "")


def usb_devices(env: Env) -> list[str]:
    """What is plugged in from outside: the usual reason a laptop cannot sleep deeply."""
    out = []
    try:
        found = sorted(env.path("/sys/bus/usb/devices").iterdir())
    except OSError:
        return out
    for d in found:
        p = "/sys/bus/usb/devices/" + d.name
        if env.read(p + "/removable") == "removable" and env.read(p + "/bDeviceClass") != "09":           # 09: a hub
            out.append(env.read(p + "/product") or "USB device")
    return out[:6]


def _load(env: Env, name: str, default: Any) -> Any:
    try:
        return json.loads(env.path(STATE + "/" + name).read_text())
    except (OSError, ValueError):
        return default


def _save(env: Env, name: str, data: Any) -> None:
    p = env.path(STATE + "/" + name)
    p.parent.mkdir(parents=True, exist_ok=True)
    t = p.with_name(p.name + ".new")
    t.write_text(json.dumps(data))
    os.chmod(t, 0o644)
    os.replace(t, p)


def _begun(action: str) -> str:
    """One file per kind: with suspend-then-hibernate the second sleep can begin while the first is still being written up."""
    return "now-%s.json" % ("".join(c for c in action if c.isalpha() or c == "-")[:40] or "suspend")


def before(env: Env, action: str) -> None:
    _save(env, _begun(action), {"wall": env.wall(), "boot": env.boot(), "action": action, "mode": sleep_mode(env), "battery": battery(env),
                            "ac": plugged_in(env), "ok": env.num("/sys/power/suspend_stats/success"), "usb": usb_devices(env)})


def after(env: Env, action: str) -> dict[str, Any] | None:
    """Called on waking: the finished record, also added to the history. None when there was no sleep to measure."""
    a = _load(env, _begun(action), None)
    env.path(STATE + "/" + _begun(action)).unlink(missing_ok=True)
    if not isinstance(a, dict) or a.get("action") != action:
        return None
    hibernated = action == "hibernate"
    # A clock that is set while the computer sleeps must not change how long it slept; hibernation starts that clock anew
    secs = env.wall() - a["wall"] if hibernated else env.boot() - a["boot"]
    ok = env.num("/sys/power/suspend_stats/success")
    if secs <= 0 or (not hibernated and ok is not None and a.get("ok") is not None and ok <= a["ok"]):
        return None                                          # the kernel refused to sleep, or was woken before it did
    r: dict[str, Any] = {"at": int(a["wall"]), "secs": round(secs), "kind": "hibernate" if hibernated else a.get("mode") or "suspend", "usb": a.get("usb") or []}
    if not hibernated and r["kind"] == "s2idle" and env.num("/sys/power/suspend_stats/max_hw_sleep"):
        r["deep"] = round(min(1.0, (env.num("/sys/power/suspend_stats/last_hw_sleep") or 0) / 1e6 / secs), 3)
    b0, b1 = a.get("battery"), battery(env)
    if b0 and b1 and not a["ac"] and not plugged_in(env) and b1["now"] <= b0["now"]:          # charging in between: no figure
        r["lost_pct"] = round((b0["now"] - b1["now"]) / b0["full"] * 100, 1)
        r["watts"] = round((b0["now"] - b1["now"]) / (secs / 3600), 2)
    r["verdict"] = verdict(r)
    _save(env, "history.json", [*_load(env, "history.json", []), r][-KEEP:])
    return r


def verdict(r: dict[str, Any]) -> str:
    """good | fair | bad | short (too short to tell) | unknown (nothing could be measured)"""
    if r["secs"] < SHORT:
        return "short"
    if r["kind"] == "hibernate":
        return "good"
    marks = []
    if "deep" in r:
        marks.append(0 if r["deep"] >= DEEP else 1 if r["deep"] >= SHALLOW else 2)
    if "lost_pct" in r and r["secs"] >= 3600:                 # a battery gauge steps by about 1%: an hour at least
        rate = r["lost_pct"] / (r["secs"] / 3600)
        marks.append(0 if rate <= DRAIN else 1 if rate <= HEAVY else 2)
    return ["good", "fair", "bad"][max(marks)] if marks else "unknown"


def span(secs: float) -> str:
    m = round(secs / 60)
    if m < 1:
        return "less than a minute"
    return f"{m} min" if m < 60 else f"{m // 60} h {m % 60} min" if m % 60 else f"{m // 60} h"


def words(r: dict[str, Any]) -> dict[str, str]:
    """{title, text, hint} in plain words."""
    title = ("Off (hibernated) for " if r["kind"] == "hibernate" else "Asleep for ") + span(r["secs"])
    bits = []
    if "lost_pct" in r:
        bits.append("no battery used" if r["lost_pct"] < 0.1 else f"used {r['lost_pct']:g}% of the battery")
    if "deep" in r and r["secs"] >= SHORT:
        bits.append(f"deep sleep {round(r['deep'] * 100)}% of the time")
    hint = ""
    if r["verdict"] in ("bad", "fair"):
        if "deep" in r and r["deep"] < DEEP:
            hint = "Something kept the computer partly awake. " + (
                "Try once without " + ", ".join(r["usb"]) + " plugged in." if r["usb"] else
                "Usually a device or a driver; a BIOS or system update often helps.")
        else:
            hint = "More battery than expected for that time." + (" Unplug " + ", ".join(r["usb"]) + " before sleep and compare." if r["usb"] else "")
    return {"title": title, "text": ", ".join(bits).capitalize() or ("Too short to judge" if r["verdict"] == "short" else "Nothing could be measured: it was plugged in"), "hint": hint}


def status(env: Env) -> dict[str, Any]:
    h = [r for r in _load(env, "history.json", []) if isinstance(r, dict)]
    out: dict[str, Any] = {"measures_depth": sleep_mode(env) == "s2idle" and bool(env.num("/sys/power/suspend_stats/max_hw_sleep")),
                           "mode": sleep_mode(env), "count": len(h), "last": None}
    judged = [r for r in h if r["verdict"] != "short"]
    if h:
        last = (judged or h)[-1]
        out["last"] = {**last, **words(last)}
    rated = [r for r in judged if r["verdict"] in ("good", "fair", "bad")][-10:]
    out["recent"] = {"nights": len(rated), "good": sum(r["verdict"] == "good" for r in rated)}
    return out


def worth_telling(env: Env, r: dict[str, Any]) -> bool:
    """Only a bad sleep of an hour or more, and not again for a week."""
    if r["verdict"] != "bad" or r["secs"] < 3600 or env.wall() - _load(env, "told.json", 0) < 7 * 86400:
        return False
    _save(env, "told.json", int(env.wall()))
    return True


def tell(env: Env, r: dict[str, Any]) -> None:
    """A notification for everyone at this computer (the hook runs as root, outside their sessions)."""
    w = words(r)
    try:
        found = sorted(env.path("/run/user").iterdir())
    except OSError:
        return
    for d in found:
        if d.name.isdigit() and int(d.name) >= 1000 and (d / "bus").exists():
            env.run(["setpriv", "--reuid", d.name, "--regid", str(d.stat().st_gid), "--clear-groups", "env", f"DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/{d.name}/bus",
                     "notify-send", "-a", "Obuntu", "-i", "battery-caution", "Your laptop didn't sleep well", f"{w['title']}. {w['text']}. {w['hint']}"], timeout=10)
