"""The lid was closed on battery, but a program holds sleep off (T3 Code does while its agents work).

The laptop would stay on without a word, and get hot in a bag. So the paired phone is asked: keep going, or sleep now. With no
answer in five minutes it sleeps. Opening the lid or plugging in ends the question. "Keep going" lasts until the work is
done, the lid opens, it is plugged in, or the battery is nearly empty.
"""
from __future__ import annotations

import json
import os
import pathlib
import subprocess
import time
from typing import Any, Callable

WAIT = 300                      # seconds without an answer
LOW = 10                        # percent: below this it sleeps whatever was answered
GOOD_LID = "/proc/acpi/button/lid"


class Env:
    def __init__(self, root: str = "/", run: Callable[..., Any] = subprocess.run, now: Callable[[], float] = time.monotonic,
                 pause: Callable[[float], None] = time.sleep) -> None:
        self.root, self.run, self.now, self.pause = pathlib.Path(root), run, now, pause

    def out(self, *argv: str) -> str:
        try:
            return str(self.run(list(argv), capture_output=True, text=True, timeout=15).stdout or "")
        except (OSError, subprocess.SubprocessError):
            return ""


def lid_closed(env: Env) -> bool:
    """False when it cannot be told: then nothing is forced to sleep."""
    states = []
    for f in env.root.joinpath(GOOD_LID.lstrip("/")).glob("*/state"):
        try:
            states.append(f.read_text())
        except OSError:
            pass
    return bool(states) and all("closed" in s for s in states)


def _supply(env: Env) -> list[dict[str, str]]:
    out = []
    try:
        found = sorted(env.root.joinpath("sys/class/power_supply").iterdir())
    except OSError:
        return out
    for d in found:
        one = {}
        for k in ("type", "scope", "online", "capacity"):
            try:
                one[k] = (d / k).read_text().strip()
            except OSError:
                one[k] = ""
        out.append(one)
    return out


def plugged_in(env: Env) -> bool:
    return any(s["type"] in ("Mains", "USB") and s["online"] == "1" for s in _supply(env))


def battery(env: Env) -> int:
    """The fullest laptop battery in percent; 100 when there is none to read."""
    v = [int(s["capacity"]) for s in _supply(env) if s["type"] == "Battery" and s["scope"] != "Device" and s["capacity"].isdigit()]
    return max(v) if v else 100


def holding(env: Env) -> list[str]:
    """Who forbids sleep right now ("block" locks only: a "delay" lock just wants a moment to tidy up)."""
    raw = env.out("busctl", "--json=short", "call", "org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager", "ListInhibitors")
    try:
        rows = json.loads(raw)["data"][0]
    except (ValueError, KeyError, IndexError, TypeError):
        return []
    return list(dict.fromkeys(str(who) for what, who, _why, mode, _uid, _pid in rows if mode == "block" and "sleep" in str(what).split(":")))


def sleep(env: Env, force: bool) -> bool:
    argv = ["systemctl", "suspend"] + (["--check-inhibitors=no"] if force else [])
    try:
        return env.run(argv, capture_output=True, text=True, timeout=60).returncode == 0
    except (OSError, subprocess.SubprocessError):
        return False


def card(who: list[str], left: float) -> dict[str, Any]:
    names = ", ".join(who)[:80] or "A program"
    return {"kind": "os-permission", "id": os.urandom(9).hex(), "summary": f"Lid closed, but {names} is still working", "action_id": "obuntu.lid",
            "program": names, "details": [{"label": "Power", "value": "On battery"}], "warn": "Without an answer the laptop sleeps in 5 minutes.",
            "allow_label": "Sleep now", "deny_label": "Keep going", "deadline": time.time() + left}


def wait(env: Env, client: Any) -> str:
    """Ask, watch and act. Returns why it ended: opened | charging | free | sleep | low | failed."""
    began, keep, asked = env.now(), False, False
    try:
        while True:
            if not lid_closed(env):
                return "opened"
            if plugged_in(env):
                return "charging"
            who = holding(env)
            if not who:                                     # the work is done: an ordinary sleep
                return "free" if sleep(env, False) else "failed"
            if battery(env) <= LOW:
                return "low" if sleep(env, True) else "failed"
            if not keep:
                left = WAIT - (env.now() - began)
                if left <= 0:
                    return "sleep" if sleep(env, True) else "failed"
                if not asked and client is not None:
                    asked = client.connected and client.post(card(who, left))[0]       # busy with another question: try again
                said = _answer(client) if asked else ""
                if said == "approve":
                    return "sleep" if sleep(env, True) else "failed"
                keep = said == "deny"
                if said == "gone":
                    asked = False
            env.pause(5 if keep else 1)
    finally:
        if client is not None:
            client.withdraw()
            client.close()


def _answer(client: Any) -> str:
    try:
        m = client.ev.get_nowait()
    except Exception:
        return ""
    return str(m.get("decision", "")) if m.get("event") == "decision" else "gone" if m.get("event") in ("gone", "expired", "cancel") else ""


def main() -> int:
    import fcntl
    run_dir = pathlib.Path(os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}")
    with open(run_dir / "obuntu-lid.lock", "w") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError:
            return 0                                        # already waiting
        client = None
        try:
            from companion.permission import BusClient
            client = BusClient()
            client.connect()
        except Exception:                                   # no phone companion: the five minutes count all the same
            client = None
        why = wait(Env(), client)
    subprocess.run(["logger", "-t", "obuntu-lid", f"lid closed while a program was working: {why}"], check=False)
    return 0 if why != "failed" else 1


if __name__ == "__main__":
    import sys
    sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
    sys.exit(main())
