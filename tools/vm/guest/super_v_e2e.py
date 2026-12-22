#!/usr/bin/env python3
"""Super+V inside a throwaway Obuntu VM clone: real Hyprland, real shell, real key codes (uinput_keys.py), a real terminal to type in.

  A  Super+V opens the history; Enter pastes the newest entry into the terminal
  B  Super+V, Down, Enter pastes the older entry
  C  Super+V twice pastes the newest entry
  D  Escape pastes nothing
  E  the window that was being typed in is gone: nothing is pasted anywhere
  F  Super+Shift+V pastes straight away, without the history

  python3 super_v_e2e.py        exit 0 when every check passes
"""
from __future__ import annotations

import json
import pathlib
import subprocess
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from obuntu_capture import Session  # noqa: E402

S = Session()
OUT = pathlib.Path("/tmp/superv-out")
bad = 0


def check(name: str, ok: bool, detail: str = "") -> None:
    global bad
    bad += not ok
    print(("PASS " if ok else "FAIL ") + name + ("" if ok else f"  [{detail[:200]}]"), flush=True)


def sh(cmd: str, timeout: float = 15) -> str:
    return S.run("sh", "-c", cmd, timeout=timeout).stdout or ""


def copy(text: str) -> None:
    subprocess.run(["wl-copy"], input=text.encode(), env=S.env, timeout=10, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(1.2)                                   # the history daemon stores it


KB = subprocess.Popen(["sudo", "python3", str(pathlib.Path(__file__).with_name("uinput_keys.py")), "--stdin"],
                      stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)


def keys(*presses: str) -> None:
    KB.stdin.write(" ".join(presses) + "\n")
    KB.stdin.flush()
    KB.stdout.readline()
    time.sleep(0.5)


def history_open() -> bool:
    return "true" in (S.run("qs", "-p", S.qs, "ipc", "call", "clipboard", "isOpen", timeout=10).stdout or "")


def terminal(cls: str) -> None:
    OUT.write_text("")
    S.dispatch("exec", f"foot -a {cls} sh -c 'stty -echo -icanon; cat > {OUT}'")
    for _ in range(40):
        time.sleep(0.25)
        S.dispatch("focuswindow", f"class:{cls}")
        if json.loads(sh("hyprctl activewindow -j") or "{}").get("class") == cls:
            break
    time.sleep(1)


def typed() -> str:
    time.sleep(1.2)
    t = OUT.read_text()
    OUT.write_text("")
    return t.replace("\x1b[200~", "").replace("\x1b[201~", "").strip("\x00")


S.run("pkill", "-x", "hypridle")                      # the idle lock would take every key
S.run("pkill", "-USR1", "-x", "hyprlock")             # this throwaway VM may have locked while it waited
for _ in range(6):                                    # terminals left by an earlier run would share the output file
    S.dispatch("closewindow", "class:^(superv.*|tt)$")
S.run("qs", "-p", S.qs, "ipc", "call", "clipboard", "close", timeout=10)
S.run("hyprctl", "reload")
if not sh("pgrep -f '[o]buntu-clipboard-daemon'"):
    S.dispatch("exec", "obuntu-clipboard-daemon")
time.sleep(2.5)
copy("older entry 111")
copy("newest entry 222")
terminal("superv1")

keys("super+v")
check("A  Super+V opens the history", history_open())
S.run("grim", "/tmp/superv.png", timeout=20)
keys("enter")
got = typed()
check("A  Enter pastes the newest entry where you were typing", got == "newest entry 222", repr(got))
check("A  and closes the history", not history_open())

keys("super+v", "down", "enter")
got = typed()
check("B  an older entry can be picked", got == "older entry 111", repr(got))

copy("newest entry 333")
keys("super+v", "super+v")
got = typed()
check("C  Super+V twice pastes the newest entry", got == "newest entry 333" and not history_open(), repr(got))

keys("super+v")
keys("esc")
got = typed()
check("D  Escape pastes nothing", got == "" and not history_open(), repr(got))

keys("super+shift+v")
got = typed()
check("F  Super+Shift+V pastes straight away", got == "newest entry 333", repr(got))

terminal("superv2")                                   # typing here now; superv1 is still open behind it
keys("super+v")
S.dispatch("closewindow", "class:superv2")
time.sleep(1)
OUT.write_text("")
keys("enter")
got = typed()
check("E  the window went away: nothing is pasted into another one", got.strip() == "", repr(got))   # the Enter itself may arrive
S.dispatch("closewindow", "class:superv1")
KB.stdin.close()
sys.exit(1 if bad else 0)
