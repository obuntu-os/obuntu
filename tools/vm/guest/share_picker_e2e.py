#!/usr/bin/env python3
"""Obuntu's screen-share picker, end to end INSIDE a throwaway Obuntu VM clone (never on a real machine).

A stand-in app (share_client.py) asks the real ScreenCast portal to share. The portal (xdg-desktop-portal-
hyprland) runs /usr/local/bin/obuntu-share-picker, which shows Obuntu's picker in the shell. The test answers
with real keys (wtype) and the real pointer, then reads what the portal decided from its own journal
("[sc] Selection: ...") and from the answer the app received:

  screen + Remember (keyboard only: Tab to the box, Space, Tab to Share)   -> screen, app remembered
  the same app asks again                                                  -> no picker at all
  Forget (CLI) then Windows tab, first window / second window               -> window:<handle>, different ones
  Region tab: arrows move, Shift+arrows resize, then a real mouse drag      -> region:<screen>@x,y,w,h
  Esc                                                                       -> nothing shared
  no Obuntu shell reachable                                                 -> plain fuzzel menu, never the Qt picker
The stock Qt picker (/usr/bin/hyprland-share-picker) is made unrunnable for the whole test, so any use fails.

    python3 share_picker_e2e.py --out shots          exit 0 when every check passes
"""
from __future__ import annotations

import argparse
import json
import pathlib
import re
import subprocess
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from obuntu_capture import Session  # noqa: E402  (the guest's session environment)

HERE = pathlib.Path(__file__).resolve().parent
RESULTS: list[dict] = []
APP = "sharetest"                      # the stand-in app's program name: the portal reports it as exe:sharetest


def check(name: str, ok: bool, detail: str = "") -> bool:
    RESULTS.append({"check": name, "ok": bool(ok), "detail": str(detail)[:300]})
    print(("PASS " if ok else "FAIL ") + name + (f"  [{str(detail)[:200]}]" if detail and not ok else ""), flush=True)
    return bool(ok)


class Rig:
    def __init__(self, out: pathlib.Path) -> None:
        self.S = Session()
        self.out = out
        out.mkdir(parents=True, exist_ok=True)
        self.t0 = time.strftime("%Y-%m-%d %H:%M:%S")
        self.seen = 0
        link = pathlib.Path("/tmp") / APP
        link.unlink(missing_ok=True)
        link.symlink_to("/usr/bin/python3")
        self.client_cmd = [str(link), "-I", str(HERE / "share_client.py")]
        self.mon = (self.S.hypr("monitors") or [{}])[0]

    # --- helpers
    def shot(self, name: str) -> None:
        self.S.run("grim", str(self.out / f"{name}.png"), timeout=30)

    def key(self, *keys: str) -> None:
        for k in keys:
            if k.startswith("Shift+"):
                self.S.run("wtype", "-M", "shift", "-k", k[6:], "-m", "shift")
            else:
                self.S.run("wtype", "-k", k)
            time.sleep(0.25)

    def typed(self, text: str) -> None:
        self.S.run("wtype", text)
        time.sleep(0.3)

    def active(self) -> str:
        r = self.S.run("qs", "-p", self.S.qs, "ipc", "call", "sharepicker", "active")
        return r.stdout.strip().strip('"') if r.returncode == 0 else ""

    def wait_picker(self, want: bool = True, secs: float = 25) -> bool:
        end = time.time() + secs
        while time.time() < end:
            if bool(self.active()) == want:
                return True
            time.sleep(0.3)
        return False

    def ask(self, start: bool = False) -> subprocess.Popen:
        """The stand-in app asks to share. start=False stops once the portal has accepted (or refused) the choice."""
        return subprocess.Popen([*self.client_cmd, "--start", "1" if start else "0", "--timeout", "60"], env=self.S.env,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

    def answer(self, p: subprocess.Popen, secs: float = 45) -> dict:
        """The app's last answer: {'stage': 'selected'|'started', 'code': 0 = shared, 1/2 = refused, ...}."""
        try:
            out, err = p.communicate(timeout=secs)
        except subprocess.TimeoutExpired:
            p.kill()
            out, err = p.communicate()
            if not (out or "").strip():
                return {"code": "timeout"}
        try:
            return json.loads(out.strip().splitlines()[-1])
        except (ValueError, IndexError):
            return {"code": "none", "err": (err or "")[-200:]}

    def selection(self, secs: float = 5) -> str:
        """What our picker handed to the portal for the latest request ('sel=' in its log; the portal's own
        journal output is buffered and arrives late, so it is not used). The portal accepting it is the
        app's SelectSources answer."""
        end = time.time() + secs
        while time.time() < end:
            lines = [l for l in self.picker_log().splitlines() if " via=" in l]
            if len(lines) > self.seen:
                self.seen = len(lines)
                m = re.search(r" sel=(\S+)", lines[-1])
                return m.group(1) if m else ""
            time.sleep(0.5)
        return ""

    def picker_log(self) -> str:
        p = pathlib.Path(self.S.env["XDG_RUNTIME_DIR"]) / "obuntu" / "share-picker.log"
        return p.read_text() if p.exists() else ""

    def store(self) -> dict:
        p = pathlib.Path.home() / ".config/obuntu/screen-share.json"
        try:
            return json.loads(p.read_text()).get("apps", {})
        except (OSError, ValueError):
            return {}

    def logical(self) -> tuple[int, int]:
        m = self.S.hypr("monitors")[0]
        w, h, sc = m["width"], m["height"], m.get("scale") or 1
        if m.get("transform", 0) % 2:
            w, h = h, w
        return round(w / sc), round(h / sc)

    def drag(self, x0: int, y0: int, x1: int, y1: int) -> None:
        """A real mouse drag from a virtual pointer (uinput): the cursor is put at the start, the left
        button held while moving, then released."""
        self.S.run("hyprctl", "dispatch", "movecursor", f"{x0} {y0}")
        time.sleep(0.6)
        subprocess.run(["sudo", "python3", str(HERE / "uinput_drag.py"), str(x1 - x0), str(y1 - y0)], env=self.S.env, timeout=60)
        time.sleep(0.6)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", type=pathlib.Path, default=pathlib.Path("shots"))
    a = ap.parse_args()
    R = Rig(a.out)
    S = R.S
    mon = R.mon.get("name", "")
    lw, lh = R.logical()

    # a clean start: no picker left open by an earlier run, portal restarted
    S.run("qs", "-p", S.qs, "ipc", "call", "sharepicker", "cancel", "")
    S.run("systemctl", "--user", "restart", "xdg-desktop-portal-hyprland.service")
    time.sleep(3)
    # the stock Qt picker must never be used: make it unrunnable (this is a throwaway clone)
    subprocess.run(["sudo", "chmod", "000", "/usr/bin/hyprland-share-picker"], check=False)
    subprocess.run(["sudo", "rm", "-f", str(pathlib.Path.home() / ".config/obuntu/screen-share.json")], check=False)
    for c in (S.hypr("clients") or []):
        if c.get("class") == "foot":
            S.dispatch("closewindow", f"address:{c['address']}")
    for t in ("Share window one", "Share window two"):
        subprocess.Popen(["foot", "-T", t], env=S.env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(2.5)
    check("the portal is up and uses Obuntu's picker", "custom_picker_binary = /usr/local/bin/obuntu-share-picker" in (pathlib.Path.home() / ".config/hypr/xdph.conf").read_text())
    check("two windows are open to share", len([c for c in S.hypr("clients") if c["class"] == "foot"]) == 2)

    # ---- 1. screen, remembered, keyboard only ------------------------------------------------------------
    p = R.ask(start=True)
    check("1 the picker opens for the app's request", R.wait_picker(True))
    time.sleep(1.0)
    R.shot("1-screens")
    check("1 it is Obuntu's own picker (a shell layer, namespace obuntu-share-picker)",
          any(x.get("namespace") == "obuntu-share-picker" for m in (S.hypr("layers") or {}).values() for lv in (m.get("levels") or {}).values() for x in lv))
    R.key("Tab", "Tab", "space")              # chip, then the Remember box; Space turns it on
    R.shot("1-remember")
    R.key("Tab", "Tab", "Return")             # Cancel, then Share
    ans = R.answer(p)
    sel = R.selection()
    check("1 the portal got the screen", sel == f"r/screen:{mon}", sel)
    check("1 the app was given a stream of the whole screen", ans.get("stage") == "started" and ans.get("code") == 0 and any(tuple(x.get("size") or ()) == (lw, lh) for x in ans.get("streams", [])), json.dumps(ans)[:200])
    check("1 the app is remembered", f"exe:{APP}" in R.store(), str(R.store()))
    check("1 the picker closed", R.wait_picker(False, 8))

    # ---- 2. the same app again: no picker ------------------------------------------------------------------
    p = R.ask(start=True)
    shown = R.wait_picker(True, 6)
    ans = R.answer(p)
    check("2 a remembered app never sees the picker and still gets the screen", not shown and ans.get("stage") == "started" and ans.get("code") == 0, f"shown={shown} {json.dumps(ans)[:160]}")
    check("2 the log says remembered", f"app=exe:{APP} remembered=yes" in R.picker_log())
    R.selection()

    # ---- 3. forget, then a window --------------------------------------------------------------------------
    S.run("obuntu-share-picker", "forget", f"exe:{APP}")
    check("3 forgotten (CLI)", f"exe:{APP}" not in R.store())
    p = R.ask()
    R.wait_picker(True)
    time.sleep(0.8)
    R.key("2")
    time.sleep(0.8)
    R.shot("3-windows")
    R.key("Return")
    ans = R.answer(p)
    sel1 = R.selection()
    check("3 the first window is chosen", re.fullmatch(r"/window:\d+", sel1) is not None, sel1)
    check("3 the portal accepted the window choice", ans.get("stage") == "selected" and ans.get("code") == 0, json.dumps(ans)[:200])
    check("3 asked again (not remembered)", f"exe:{APP}" not in R.store())
    p = R.ask()
    R.wait_picker(True)
    time.sleep(0.8)
    R.key("2", "Right")
    R.shot("3-windows-second")
    R.key("Return")
    ans = R.answer(p)
    sel2 = R.selection()
    check("3 the second window is a different one", re.fullmatch(r"/window:\d+", sel2) is not None and sel2 != sel1, f"{sel1} {sel2}")

    # ---- 4. region: keyboard, then a real drag ----------------------------------------------------------
    p = R.ask()
    R.wait_picker(True)
    time.sleep(0.8)
    R.key("3", "Right", "Right", "Shift+Down")
    R.shot("4-region-keys")
    x, y, w, h = lw // 4 + 48, lh // 4, lw // 2, lh // 2 + 24
    R.key("Return")
    ans = R.answer(p)
    sel = R.selection()
    want = f"/region:{mon}@{x},{y},{w},{h}"
    check("4 region by keyboard: the portal got exactly the moved and resized area (screen pixels)", sel == want, f"{sel} != {want}")
    check("4 the portal accepted the region choice", ans.get("stage") == "selected" and ans.get("code") == 0, json.dumps(ans)[:200])
    p = R.ask()
    R.wait_picker(True)
    time.sleep(1.0)
    R.key("3")
    time.sleep(0.5)
    r = S.run("qs", "-p", S.qs, "ipc", "call", "ui", "describe", timeout=20)
    box = None
    try:
        for win in json.loads(r.stdout[r.stdout.index("{"):])["windows"]:
            for c in win.get("controls", []):
                if c.get("name", "").startswith("Region on"):
                    box = (win.get("x", 0) + c["x"], win.get("y", 0) + c["y"], c["w"], c["h"])
    except (ValueError, KeyError):
        pass
    if box:
        bx, by, bw, bh = box
        x0, y0, x1, y1 = bx + bw // 4, by + bh // 4, bx + bw * 3 // 4, by + bh // 2
        R.drag(x0, y0, x1, y1)
        cur = S.run("hyprctl", "cursorpos").stdout.replace(",", " ").split()      # where the pointer really ended (pointer acceleration)
        ex, ey = (int(float(cur[0])), int(float(cur[1]))) if len(cur) >= 2 else (x1, y1)
        R.shot("4-region-drag")
        R.key("Return")
        ans = R.answer(p)
        sel = R.selection()
        m = re.fullmatch(rf"/region:{re.escape(mon)}@(\d+),(\d+),(\d+),(\d+)", sel)
        k = lw / bw                                              # preview pixels -> screen pixels
        want = [round((x0 - bx) * k), round((y0 - by) * k), round((ex - x0) * k), round((ey - y0) * k)]
        want[2] = min(want[2], lw - want[0])                     # the area stops at the screen's edge
        want[3] = min(want[3], lh - want[1])
        got = tuple(int(v) for v in m.groups()) if m else ()
        ok = bool(m) and all(abs(g - e) <= max(8, lw // 40) for g, e in zip(got, want)) and got[2] > lw // 8
        check("4 region by real mouse drag: the area dragged on the preview, in screen pixels", ok, f"{sel} want about {want}")
    else:
        check("4 region drag: the region preview was found", False, r.stdout[:200])
        R.key("Escape")
        R.answer(p)
        R.selection()

    # ---- 5. Esc shares nothing -----------------------------------------------------------------------------
    p = R.ask()
    R.wait_picker(True)
    time.sleep(0.6)
    R.key("Escape")
    ans = R.answer(p)
    check("5 Esc: nothing shared, the app is told no", ans.get("stage") == "selected" and ans.get("code") not in (0, None), json.dumps(ans)[:200])
    check("5 the picker closed", R.wait_picker(False, 8))
    check("5 the log says cancelled", "cancelled" in R.picker_log())

    # ---- 6. no shell reachable: a plain menu, never the Qt picker -----------------------------------------
    env = dict(S.env, XDG_CONFIG_HOME="/tmp/nocfg", XDPH_WINDOW_SHARING_LIST="7[HC>]foot[HT>]Share window one[HE>]0[HA>]")
    pathlib.Path("/tmp/nocfg/quickshell/obuntu").mkdir(parents=True, exist_ok=True)
    pathlib.Path("/tmp/nocfg/quickshell/obuntu/shell.qml").write_text("import Quickshell\nScope {}\n")   # a shell with no picker in it
    pp = subprocess.Popen(["/usr/local/bin/obuntu-share-picker"], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    time.sleep(4)
    R.shot("6-fallback-menu")
    S.run("pgrep", "-x", "fuzzel")
    R.typed("Screen")
    R.key("Return")
    try:
        out, _ = pp.communicate(timeout=20)
    except subprocess.TimeoutExpired:
        pp.kill()
        out = ""
    check("6 without the shell: fuzzel menu lists the screens and the choice reaches the portal", out.strip() == f"[SELECTION]/screen:{mon}", out)

    subprocess.run(["sudo", "chmod", "755", "/usr/bin/hyprland-share-picker"], check=False)
    json.dump(RESULTS, open(a.out / "report.json", "w"), indent=1)
    return 0 if all(r["ok"] for r in RESULTS) else 1


if __name__ == "__main__":
    sys.exit(main())
