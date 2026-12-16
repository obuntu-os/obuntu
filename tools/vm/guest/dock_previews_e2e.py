#!/usr/bin/env python3
"""Dock window previews, end to end INSIDE a throwaway Obuntu VM clone (never on a real machine).

Opens three windows of one app (plus one of another), then drives the real dock with the real pointer
(`hyprctl dispatch movecursor`, `mouse:272` for clicks) and real keys (wtype):

  hover (~0.4 s)      popover with one card per window, live thumbnails, keyboard focus stays on the app
  leave               popover goes away (grace delay)
  click, 3 windows    picker opens (nothing is raised yet); Down + Enter focus another window
  close ×             closes only that window
  minimised window    shown dimmed, choosing it restores it
  previews Off        titles only
  second click        cycles windows
  sensitive window    a window titled like a password prompt is blurred (see the screenshot)

Screenshots (of the guest's own screen) go to --out; the JSON report says which checks passed.

    python3 dock_previews_e2e.py --out shots          exit 0 when every check passes
"""
from __future__ import annotations

import argparse
import json
import pathlib
import subprocess
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from obuntu_capture import Session  # noqa: E402  (the guest's session environment)

RESULTS: list[dict] = []


def check(name: str, ok: bool, detail: str = "") -> bool:
    RESULTS.append({"check": name, "ok": bool(ok), "detail": str(detail)[:200]})
    print(("PASS " if ok else "FAIL ") + name + (f"  [{str(detail)[:160]}]" if detail and not ok else ""), flush=True)
    return bool(ok)


class Rig:
    def __init__(self, out: pathlib.Path) -> None:
        self.S = Session()
        self.out = out
        out.mkdir(parents=True, exist_ok=True)
        self.base: dict[str, bytes] = {}

    def clients(self) -> list[dict]:
        return self.S.hypr("clients") or []

    def of(self, cls: str) -> list[dict]:
        return sorted((c for c in self.clients() if c.get("class") == cls), key=lambda c: c.get("focusHistoryID", 0))

    def active(self) -> dict:
        return self.S.hypr("activewindow") or {}

    def shot(self, name: str) -> None:
        self.S.run("grim", str(self.out / f"{name}.png"), timeout=30)

    def dock_layer(self) -> dict:
        for mon in (self.S.hypr("layers") or {}).values():
            for lv in (mon.get("levels") or {}).values():
                for x in lv:
                    if x.get("namespace") == "obuntu-dock":
                        return x
        raise RuntimeError("no dock layer")

    def tile(self, name: str) -> tuple[int, int, int, int]:
        """A dock tile's screen rect (x, y, w, h): the dock layer's origin + the control's rect from `ui describe`."""
        r = self.S.run("qs", "-p", self.S.qs, "ipc", "call", "ui", "describe", timeout=15)
        txt = r.stdout[r.stdout.index("{"):]
        lay = self.dock_layer()
        for w in json.loads(txt)["windows"]:
            if w.get("w") == lay["w"] and w.get("h") == lay["h"]:       # the dock's own window (same size as its layer)
                for c in w["controls"]:
                    if c["name"].startswith(name):
                        return lay["x"] + c["x"], lay["y"] + c["y"], c["w"], c["h"]
        raise RuntimeError(f"no dock tile {name!r}")

    def move(self, x: int, y: int) -> None:
        self.S.run("hyprctl", "dispatch", "movecursor", f"{int(x)} {int(y)}")

    def click(self, button: str = "left") -> None:
        self.S.run("wlrctl", "pointer", "click", button)

    def key(self, k: str) -> None:
        self.S.run("wtype", "-k", k)

    def region(self, x: int, y: int, w: int, h: int) -> bytes:
        r = subprocess.run(["grim", "-g", f"{x},{y} {w}x{h}", "-t", "ppm", "-"], env=self.S.env, capture_output=True, timeout=30)
        return r.stdout

    def changed(self, name: str, box: tuple[int, int, int, int]) -> float:
        """Fraction of the region's pixels that differ from the baseline taken with no popover."""
        cur, base = self.region(*box), self.base.setdefault(name, b"")
        if not base:
            self.base[name] = cur
            return 0.0
        n = min(len(cur), len(base)) // 3
        diff = sum(1 for i in range(0, n * 3, 3) if cur[i:i + 3] != base[i:i + 3])
        return diff / max(1, n)


    def bounds(self, name: str, box: tuple[int, int, int, int]) -> tuple[int, int, int, int]:
        """Bounding box (screen coords) of what changed since the baseline: where the popover is on screen."""
        x, y, w, h = box
        cur, base = self.region(*box), self.base[name]
        hdr = len(cur) - w * h * 3                       # PPM header
        bhdr = len(base) - w * h * 3
        rows: dict[int, list[int]] = {}
        for j in range(h):
            d = [i for i in range(w) if cur[hdr + (j * w + i) * 3:hdr + (j * w + i) * 3 + 3] != base[bhdr + (j * w + i) * 3:bhdr + (j * w + i) * 3 + 3]]
            if len(d) > 40:                               # window borders and cursors change a few pixels, a popover hundreds
                rows[j] = d
        if not rows:
            return (0, 0, 0, 0)
        count: dict[int, int] = {}
        for d in rows.values():
            for i in d:
                count[i] = count.get(i, 0) + 1
        cols = [i for i, n in count.items() if n >= len(rows) // 2]
        return x + min(cols), y + min(rows), x + max(cols), y + max(rows)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", type=pathlib.Path, default=pathlib.Path("shots"))
    a = ap.parse_args()
    R = Rig(a.out)
    S = R.S
    S.run("obuntu-dock", "set", "previews", "on")
    for c in R.of("foot"):
        S.dispatch("closewindow", f"address:{c['address']}")
    time.sleep(1)
    titles = ("Alpha window", "Beta window", "Gamma window")
    for t in titles:
        subprocess.Popen(["foot", "-T", t], env=S.env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(2.5)
    foot = R.of("foot")
    check("three windows of one app are open", len(foot) == 3, f"{len(foot)}")
    tx, ty, tw, th = R.tile("Terminal")
    cx, cy = tx + tw // 2, ty + th // 2
    box = (max(0, cx - 420), max(0, ty - 200), 840, 165)         # where the popover appears
    R.move(900, 300); time.sleep(1.5)
    R.changed("pop", box)                                        # baseline: no popover
    focus0 = R.active().get("address")

    # ---- hover ---------------------------------------------------------------------------
    def card_at(i: int, dx: int = 90, dy: int = 60) -> tuple[int, int]:
        """Screen position inside card i of the open popover (found from what changed on screen)."""
        bx0, by0, _, _ = R.bounds("pop", box)
        return bx0 + 6 + (i % 4) * 180 + dx, by0 + 6 + (i // 4) * 132 + dy

    def away() -> float:
        """Pointer off the dock; returns how much of the popover's region still differs from the baseline, then
        takes a fresh baseline (windows move and change focus between steps)."""
        R.move(900, 300); time.sleep(1.3)
        left = R.changed("pop", box)
        R.base.pop("pop", None); R.changed("pop", box)
        return left

    R.move(cx, cy); time.sleep(0.15)
    check("hover: no popover after 150 ms", R.changed("pop", box) < 0.03)
    time.sleep(1.5)
    frac = R.changed("pop", box)
    R.shot("1-hover-popover")
    check("hover: the popover opens after the hover delay", frac > 0.08, f"{frac:.2f} of the region changed")
    check("hover: keyboard focus stays on the app being typed into", R.active().get("address") == focus0)
    check("leave: the popover goes away", away() < 0.03)

    # ---- click with several windows: picker, Down + Enter -----------------------------------
    R.move(cx, cy); time.sleep(0.3); R.click(); time.sleep(1.5)
    R.shot("2-picker")
    check("click on a 3-window app opens the picker and raises nothing", R.changed("pop", box) > 0.08 and R.active().get("address") == focus0)
    R.key("Down"); time.sleep(0.3); R.key("Return"); time.sleep(1.0)
    now = R.active()
    check("picker: Down + Enter focuses a window and closes the picker", now.get("address") != focus0 and now.get("class") == "foot" and R.changed("pop", box) < 0.03, now.get("title", ""))
    away()

    # ---- close × closes only that window -----------------------------------------------------
    R.move(cx, cy); time.sleep(1.5)
    R.move(*card_at(1)); time.sleep(0.4)
    R.shot("3-close-hover")
    R.move(*card_at(1, 157, 19)); time.sleep(0.3)
    R.click(); time.sleep(1.5)
    left = sorted(c["title"] for c in R.of("foot"))
    check("close ×: exactly that window (Beta) closed", left == ["Alpha window", "Gamma window"], str(left))
    away()

    # ---- minimised window: dimmed, choosing it restores it ------------------------------------
    alpha = next(c for c in R.of("foot") if c["title"] == "Alpha window")
    S.run("obuntu-window", "minimise", alpha["address"]); time.sleep(1.0)
    R.move(cx, cy); time.sleep(1.5)
    R.shot("4-minimised-dimmed")
    R.move(*card_at(0)); time.sleep(0.3); R.click(); time.sleep(1.5)
    back = next((c for c in R.of("foot") if c["title"] == "Alpha window"), {})
    check("minimised window: clicking its card restores it", back.get("workspace", {}).get("name") not in (None, "special:minimized"), str(back.get("workspace")))
    away()

    # ---- second click on the icon cycles ---------------------------------------------------------
    R.move(cx, cy); time.sleep(0.3); R.click(); time.sleep(1.2)
    opened = R.changed("pop", box) > 0.08
    before = R.active().get("address")
    R.click(); time.sleep(1.2)
    after = R.active().get("address")
    check("first click opens the picker", opened)
    check("second click on the icon cycles to the next window and closes the picker", after != before and R.changed("pop", box) < 0.03, f"{before} -> {after}")
    away()

    # ---- Esc closes the picker without doing anything ---------------------------------------------
    R.move(cx, cy); time.sleep(0.3); R.click(); time.sleep(1.2)
    keep = R.active().get("address")
    R.key("Escape"); time.sleep(0.8)
    check("picker: Esc closes it and changes nothing", R.changed("pop", box) < 0.03 and R.active().get("address") == keep)
    away()

    # ---- Window previews: Off = titles only -----------------------------------------------------
    S.run("obuntu-dock", "set", "previews", "off"); time.sleep(1.5)
    R.move(cx, cy); time.sleep(1.5)
    R.shot("5-previews-off")
    check("previews Off: the popover still opens (titles only)", R.changed("pop", (box[0], box[1] + 100, box[2], 50)) > 0.05)
    away()
    S.run("obuntu-dock", "set", "previews", "on"); time.sleep(1.5)

    # ---- a window that looks like a password prompt is blurred ---------------------------------
    subprocess.Popen(["foot", "-T", "Enter Password"], env=S.env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(2.5)
    S.run("wtype", "secret-looking text")
    R.move(cx, cy); time.sleep(2.0)
    R.shot("6-sensitive-blurred")
    away()
    S.dispatch("closewindow", "title:Enter Password")

    json.dump(RESULTS, open(a.out / "report.json", "w"), indent=1)
    return 0 if all(r["ok"] for r in RESULTS) else 1


if __name__ == "__main__":
    sys.exit(main())
