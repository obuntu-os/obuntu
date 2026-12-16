#!/usr/bin/env python3
"""gym_guest: the Obuntu Gym's helper INSIDE a throwaway datagen VM.

The host (tools/gym/gym.py) copies tools/gym/ to ~/gym/ in the guest, plus tools/vm/guest/obuntu_capture.py
and tools/datasets/gen_ui_grounding.py into ~/gym/guest/, then runs every task command through here so it
gets the guest's Hyprland session environment (obuntu_capture.Session: XDG_RUNTIME_DIR, WAYLAND_DISPLAY,
HYPRLAND_INSTANCE_SIGNATURE, the session D-Bus, accessibility on).

  gym_guest.py exec 'SHELL CMD'          run CMD with sh -c in the session; prints its stdout, exits with its rc
  gym_guest.py spawn ARGV...             start a GUI app detached (setsid) in the session
  gym_guest.py wait-window REGEX [-t S]  wait until a window whose class or title matches REGEX exists
  gym_guest.py open-url URL              open URL in the default browser (detached)
  gym_guest.py make-png PATH [W H]       write a small solid-colour PNG (stdlib only)
  gym_guest.py mockweb-start             start the mock web suite on 127.0.0.1:8765 (detached), wait for it
  gym_guest.py mock-reset                put the mock web suite back to its seed state
  gym_guest.py clients                   window addresses as JSON (before a task)
  gym_guest.py close-new ADDR,ADDR,...   close every window NOT in that list (after a task)

Task setup/teardown commands can call this as "$GYMCTL <subcommand>".
Refuses to run anywhere but an obuntu_vm datagen VM (same guard as obuntu_capture.py), because task
setup deletes and rewrites files and settings in the user's home.
"""
from __future__ import annotations

import json
import os
import pathlib
import re
import struct
import subprocess
import sys
import time
import urllib.request
import zlib

HERE = pathlib.Path(__file__).resolve().parent
GYM_HOME = HERE.parent
MOCK_PORT = 8765


def session():
    sys.path.insert(0, str(HERE))
    import obuntu_capture as C  # noqa: E402  (pushed next to this file by gym.py)
    why = C.refusal(True)
    if why:
        sys.exit(f"gym_guest: {why}")
    s = C.Session()
    s.env.update(GYM_HOME=str(GYM_HOME), GYMCTL=f"{sys.executable} {pathlib.Path(__file__).resolve()}",
                 MOCKWEB=f"http://127.0.0.1:{MOCK_PORT}", OBUNTU_DATAGEN_DISPOSABLE="1")
    return s


def png_bytes(w: int, h: int, rgb: tuple[int, int, int] = (70, 130, 180)) -> bytes:
    row = b"\x00" + bytes(rgb) * w
    raw = zlib.compress(row * h, 9)

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", raw) + chunk(b"IEND", b""))


def mock_up() -> bool:
    try:
        urllib.request.urlopen(f"http://127.0.0.1:{MOCK_PORT}/state?app=wiki", timeout=2).read()
        return True
    except Exception:
        return False


def main(argv: list[str]) -> int:
    if not argv:
        print(__doc__)
        return 2
    cmd, args = argv[0], argv[1:]
    if cmd == "make-png":  # no session needed
        w, h = (int(args[1]), int(args[2])) if len(args) >= 3 else (640, 400)
        p = pathlib.Path(os.path.expanduser(args[0]))
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(png_bytes(w, h))
        return 0
    s = session()
    if cmd == "exec":
        try:
            r = subprocess.run(["sh", "-c", " ".join(args)], env=s.env, capture_output=True, text=True,
                               timeout=float(os.environ.get("GYM_EXEC_TIMEOUT", "900")))
        except subprocess.TimeoutExpired as e:
            sys.stdout.write(e.stdout.decode() if isinstance(e.stdout, bytes) else (e.stdout or ""))
            return 124
        sys.stdout.write(r.stdout)
        sys.stderr.write(r.stderr[-4000:])
        return r.returncode
    if cmd == "spawn":
        subprocess.Popen(["setsid", "-f", *args], env=s.env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                         stdin=subprocess.DEVNULL, start_new_session=True)
        return 0
    if cmd == "open-url":
        subprocess.Popen(["setsid", "-f", "xdg-open", args[0]], env=s.env, stdout=subprocess.DEVNULL,
                         stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL, start_new_session=True)
        return 0
    if cmd == "wait-window":
        timeout = float(args[args.index("-t") + 1]) if "-t" in args else 30.0
        rx = re.compile(args[0])
        end = time.time() + timeout
        while time.time() < end:
            for c in s.hypr("clients") or []:
                if rx.search(str(c.get("class", ""))) or rx.search(str(c.get("title", ""))):
                    time.sleep(1.0)  # let it finish mapping before the agent looks
                    return 0
            time.sleep(0.5)
        print(f"no window matching {args[0]!r} after {timeout:.0f}s", file=sys.stderr)
        return 1
    if cmd == "mockweb-start":
        if mock_up():
            return 0
        state = pathlib.Path.home() / ".local/state/obuntu-gym/mockweb.json"
        subprocess.Popen(["setsid", "-f", sys.executable, str(GYM_HOME / "mockweb" / "server.py"), "serve",
                          "--port", str(MOCK_PORT), "--state", str(state)], env=s.env, stdout=subprocess.DEVNULL,
                         stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL, start_new_session=True)
        for _ in range(40):
            if mock_up():
                return 0
            time.sleep(0.25)
        return 1
    if cmd == "mock-reset":
        urllib.request.urlopen(urllib.request.Request(f"http://127.0.0.1:{MOCK_PORT}/reset", data=b"",
                                                      method="POST"), timeout=5).read()
        return 0
    if cmd == "clients":
        print(json.dumps(sorted(c.get("address", "") for c in s.hypr("clients") or [])))
        return 0
    if cmd == "close-new":
        keep = set(a for a in (args[0] if args else "").split(",") if a)
        for c in s.hypr("clients") or []:
            if c.get("address") not in keep:
                s.dispatch("closewindow", f"address:{c['address']}")
        time.sleep(1.0)
        for c in s.hypr("clients") or []:  # anything that ignored the polite close (only windows the task opened)
            if c.get("address") not in keep and c.get("pid", 0) > 1:
                s.run("kill", str(c["pid"]))
        return 0
    print(f"unknown command {cmd!r}\n{__doc__}", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
