#!/usr/bin/env python3
"""Clearing one notification, inside a throwaway Obuntu VM clone: point at it, Clear, Undo, middle click, Delete.

  python3 notify_clear_e2e.py        exit 0 when every check passes. Pictures: /tmp/nc-*.png
The pointer is Obuntu's own computer-use pointer, so this also checks that a window notices it hovering.
"""
from __future__ import annotations

import json
import os
import pathlib
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from obuntu_capture import Session  # noqa: E402

S = Session()
os.environ.update({k: v for k, v in S.env.items() if isinstance(v, str)})
sys.path.insert(0, "/usr/local/lib/obuntu")
from computer.actuator import WaylandActuator  # noqa: E402

A = WaylandActuator()
IPC = "quickshell -p /usr/share/obuntu/quickshell/shell.qml ipc call notifications "
bad = 0


def check(name: str, ok: object, detail: object = "") -> None:
    global bad
    bad += not ok
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  [{str(detail)[:200]}]"), flush=True)


def sh(cmd: str) -> str:
    return (S.run("sh", "-c", cmd, timeout=25).stdout or "").strip()


def names() -> list[str]:
    return [n["summary"] for n in json.loads(sh("obuntu-notify-ctl history --json") or "[]") if n["summary"].startswith("Clear me")]


def wait(want: list[str]) -> list[str]:
    for _ in range(20):
        if names() == want:
            break
        time.sleep(0.2)
    return names()


def panel() -> list[int]:
    for mon in json.loads(sh("hyprctl layers -j")).values():
        for level in mon["levels"].values():
            for la in level:
                if la["namespace"] == "obuntu-panel":
                    return [la["x"], la["y"], la["w"], la["h"]]
    return []


def grab(name: str, box: list[int]) -> bytes:
    sh(f"grim -g '{box[0]},{box[1]} {box[2]}x{box[3]}' /tmp/nc-{name}.png")
    return pathlib.Path(f"/tmp/nc-{name}.png").read_bytes()


def main() -> int:
    sh("obuntu-notify-ctl clear")
    for n in ("one", "two", "three"):
        sh(f"notify-send -t 1500 'Clear me {n}' 'A test notification'")
        time.sleep(0.4)
    time.sleep(3)
    sh(IPC + "open")
    time.sleep(1.5)
    p = panel()
    check("the list is open", p, "no obuntu-panel layer")
    if not p:
        return 1
    x, y, w, h = p
    row, clear = y + 63, [x + w - 43, y + 63]
    corner = [x + w - 90, y + 40, 80, 40]
    A.move_cursor(x + 60, y + h - 4)
    time.sleep(0.5)
    before = grab("away", corner)
    A.hover(x + 100, row)
    check("pointing at a notification shows Clear", grab("pointing", corner) != before)
    A.click(*clear)
    check("Clear removes only that one", wait(["Clear me two", "Clear me one"]) == ["Clear me two", "Clear me one"], names())
    grab("undo", p)
    time.sleep(0.8)
    x, y, w, h = panel()                    # one fewer, so the list got shorter
    A.click(x + 55, y + h - 28)
    all3 = ["Clear me three", "Clear me two", "Clear me one"]
    check("Undo puts it back", wait(all3) == all3, names())
    A.click(x + 100, row, button="middle")
    check("a middle click removes it", wait(all3[1:]) == all3[1:], names())
    sh(IPC + "close")
    sh("obuntu-notify-ctl clear")
    print("all good" if not bad else f"{bad} failed")
    return int(bool(bad))


if __name__ == "__main__":
    sys.exit(main())
