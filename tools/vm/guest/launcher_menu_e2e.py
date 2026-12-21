#!/usr/bin/env python3
"""Right-click options on every row of Super+Space and on the All apps grid, end to end INSIDE a throwaway Obuntu
VM clone (never on a real machine), with the REAL pointer (`hyprctl dispatch movecursor`, `wlrctl pointer click`)
and real keys (wtype):

  Recent apps row, menu group, setting, file result   right-click opens the options menu at the pointer
  a left-click elsewhere while it is open             only dismisses it (nothing launches, the launcher stays open)
  hover while it is open                              does not move the selection
  a click on the menu's padding                       stays on the menu
  All apps grid tile                                  the same menu; Uninstall… goes only as far as the confirm, then Cancel

Nothing is installed or removed. Screenshots (of the guest's own screen) go to --out, the JSON report says which checks passed.

    python3 launcher_menu_e2e.py --out shots          exit 0 when every check passes
"""
from __future__ import annotations

import argparse
import configparser
import json
import pathlib
import subprocess
import sys
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))   # obuntu_capture.py and vm_guard.py are pushed side by side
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

    def ipc(self, *a: str) -> str:
        r = self.S.run("qs", "-p", self.S.qs, "ipc", "call", *a, timeout=15)
        return (r.stdout or "").strip().strip('"')

    def shot(self, name: str) -> None:
        self.S.run("grim", str(self.out / f"{name}.png"), timeout=30)

    def layer(self, ns: str) -> dict:
        for mon in (self.S.hypr("layers") or {}).values():
            for lv in (mon.get("levels") or {}).values():
                for x in lv:
                    if x.get("namespace") == ns:
                        return x
        return {}

    def controls(self, ns: str) -> list[dict]:
        """Controls of one shell window with their SCREEN rects (layer origin + control rect)."""
        r = self.S.run("qs", "-p", self.S.qs, "ipc", "call", "ui", "describe", timeout=20)
        try:
            data = json.loads(r.stdout[r.stdout.index("{"):])
        except ValueError:
            return []
        lay = self.layer(ns)
        out = []
        for w in data["windows"]:
            # `ui describe` names the launcher's window by its own namespace when the layer-shell
            # namespace is readable and "quickshell" when it is not; the screen rect is the launcher layer's either way
            if w.get("ns") in (ns, "quickshell"):
                for c in w["controls"]:
                    out.append({**c, "sx": lay.get("x", 0) + c["x"], "sy": lay.get("y", 0) + c["y"]})
        return out

    def find(self, ns: str, name: str, role: str | None = None) -> dict | None:
        for c in self.controls(ns):
            if c["name"] == name and (role is None or c.get("role") == role):
                return c
        return None

    def move(self, x: float, y: float) -> None:
        self.S.run("hyprctl", "dispatch", "movecursor", f"{int(x)} {int(y)}")
        time.sleep(0.25)

    def click(self, button: str = "left") -> None:
        self.S.run("wlrctl", "pointer", "click", button)
        time.sleep(0.5)

    def key(self, k: str) -> None:
        self.S.run("wtype", "-k", k)
        time.sleep(0.3)

    def at(self, c: dict, fx: float = 0.35, fy: float = 0.5) -> tuple[float, float]:
        return c["sx"] + c["w"] * fx, c["sy"] + c["h"] * fy

    def right_click(self, c: dict) -> None:
        self.move(*self.at(c)); self.click("right")

    def left_click(self, c: dict) -> None:
        self.move(*self.at(c)); self.click("left")

    def windows(self) -> int:
        return len(self.S.hypr("clients") or [])


def installed_apps(n: int) -> list[tuple[str, str]]:
    """(desktop id, name) of the first apps the shell lists (no NoDisplay / Hidden)."""
    out = []
    for f in sorted(pathlib.Path("/usr/share/applications").glob("*.desktop")):
        cp = configparser.ConfigParser(interpolation=None, strict=False)
        try:
            cp.read(f, encoding="utf-8")
            e = cp["Desktop Entry"]
        except Exception:
            continue
        if e.get("NoDisplay", "").lower() == "true" or e.get("Hidden", "").lower() == "true" or e.get("Type") != "Application":
            continue
        if e.get("Name") and not e.get("Name[en]"):
            out.append((f.stem, e["Name"]))
    return out[:n]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", type=pathlib.Path, default=pathlib.Path("shots"))
    a = ap.parse_args()
    R = Rig(a.out)
    S = R.S
    home = pathlib.Path.home()
    apps = installed_apps(4)
    (home / ".local/state/obuntu").mkdir(parents=True, exist_ok=True)
    (home / ".local/state/obuntu/launcher-recent.json").write_text(json.dumps({i: {"n": 9 - k, "t": int(time.time() * 1000)} for k, (i, _) in enumerate(apps)}))
    (home / "zyxq-notes.txt").write_text("notes")
    S.run("sh", "-c", "rm -f ~/.config/obuntu/launcher-favourites.json")
    time.sleep(1)
    ctx = lambda: R.ipc("launcher", "ctx")           # noqa: E731
    st = lambda: R.ipc("launcher", "state")          # noqa: E731
    LN = "obuntu-launcher"

    # ---- a Recent apps row ----------------------------------------------------------------------
    R.ipc("launcher", "open", "root"); time.sleep(1.2)
    name = apps[0][1]
    row = None
    for _ in range(8):                      # the shell watches launcher-recent.json; give it a moment to reload
        row = R.find(LN, name)
        if row:
            break
        time.sleep(1)
    check("Recent apps: the app's row is on screen", row is not None, name)
    if not row:
        raw = R.S.run("qs", "-p", R.S.qs, "ipc", "call", "ui", "describe", timeout=20)
        print("describe rc", raw.returncode, "stdout", (raw.stdout or "")[:500].replace("\n", " "), "stderr", (raw.stderr or "")[-300:], flush=True)
        names = [c["name"] for c in R.controls(LN)]
        print("launcher state:", st(), "| layer:", R.layer(LN), "| controls:", names[:40], flush=True)
        R.shot("0-recent-missing")
        json.dump(RESULTS, open(a.out / "report.json", "w"), indent=1)
        return 1
    R.right_click(row)
    R.shot("1-recent-app-menu")
    check("Recent apps: a real right-click opens the options menu", ctx().startswith("menu|0|Open;"), ctx())
    check("Recent apps: it has Add to favourites, Pin to dock, App info, Uninstall…", all(x in ctx() for x in ("Add to favourites", "Pin to dock", "App info", "Uninstall…")), ctx())
    openitem = R.find(LN, "Open", "menuitem") or R.find(LN, "Open")
    check("Recent apps: the menu opens at the pointer", bool(openitem) and abs(openitem["sx"] - R.at(row)[0]) < 330 and abs(openitem["sy"] - R.at(row)[1]) < 260, str(openitem))

    # ---- hover is ignored while it is open, a click on its padding stays ------------------------
    sel0 = R.ipc("launcher", "sel")
    other = R.find(LN, apps[2][1]) or R.find(LN, apps[1][1])
    if other:
        R.move(*R.at(other)); R.move(R.at(other)[0] + 12, R.at(other)[1] + 2); time.sleep(0.4)
        check("hover while the menu is open does not move the selection", R.ipc("launcher", "sel") == sel0, f"{sel0} -> {R.ipc('launcher', 'sel')}")
    if openitem:
        R.move(openitem["sx"] - 2, openitem["sy"] + openitem["h"] / 2); R.click("left")
        check("a left-click on the menu's padding does not dismiss it or fall through", ctx().startswith("menu|"), ctx())
        R.click("right")
        check("a right-click on the menu's padding stays on the menu too", ctx().startswith("menu|") and st().startswith("true|root"), ctx())

    # ---- a left-click elsewhere only dismisses --------------------------------------------------
    before = R.windows()
    if other:
        R.move(*R.at(other, 0.08)); R.click("left")      # left of the pointer-anchored menu, not on its padding
        time.sleep(1.0)
        check("a left-click on another row while open only dismisses the menu", ctx() == "closed" and st().startswith("true|root|"), f"{ctx()} {st()}")
        check("nothing was launched by that click", R.windows() == before, f"{before} -> {R.windows()}")
    R.shot("2-after-dismiss")

    # ---- Esc closes only the menu (Menu key opens it) ------------------------------------------
    R.key("Menu")
    check("the Menu key opens the options for the picked row", ctx().startswith("menu|"), ctx())
    time.sleep(0.8)
    pre = (ctx(), st())
    R.key("Escape")
    time.sleep(0.4)
    print("before Esc:", pre, "after:", ctx(), st(), flush=True)
    check("Esc closes only the menu; the launcher stays", ctx() == "closed" and st().startswith("true|"), f"{ctx()} {st()}")

    # ---- a menu group and a setting ---------------------------------------------------------------
    grp = R.find(LN, "Connect")
    check("menu group: Connect is on screen", grp is not None)
    if grp:
        R.right_click(grp)
        R.shot("3-group-menu")
        check("menu group: right-click gives Open, Pin to favourites, Assign keyboard shortcut…, Copy command", ctx() == "menu|0|Open;Pin to favourites;Assign keyboard shortcut…;Copy command", ctx())
        R.key("Escape")
    R.ipc("launcher", "search", "night light"); time.sleep(1.0)
    setting = R.find(LN, "Night light") or next((c for c in R.controls(LN) if c["name"].lower().startswith("night light")), None)
    check("setting: a search finds Night light", setting is not None)
    if setting:
        R.right_click(setting)
        R.shot("4-setting-menu")
        check("setting: right-click gives the action options", ctx() == "menu|0|Open;Pin to favourites;Assign keyboard shortcut…;Copy command", ctx())
        for _ in range(2):
            R.key("Down"); time.sleep(0.3)
        check("setting: two Down keys land on Assign keyboard shortcut…", ctx().startswith("menu|2|"), ctx())
        R.key("Return"); time.sleep(1.0)
        sp = R.ipc("shortcuts", "state")
        check("setting: Assign keyboard shortcut… opens Super+K asking for keys for it", sp.startswith("true|capture|"), sp)
        R.shot("5-assign-shortcut")
        R.ipc("shortcuts", "close"); time.sleep(0.5)

    # ---- a file result --------------------------------------------------------------------------
    R.ipc("launcher", "search", "/ zyxq-notes"); time.sleep(2.0)
    frow = R.find(LN, "zyxq-notes.txt")
    check("file result: the file search finds the file", frow is not None)
    if frow:
        R.right_click(frow)
        R.shot("6-file-menu")
        check("file result: right-click gives Open, Open containing folder, Copy path", ctx() == "menu|0|Open;Open containing folder;Copy path", ctx())
        R.key("Escape")
    R.ipc("launcher", "close"); time.sleep(0.5)

    # ---- the All apps grid ------------------------------------------------------------------------
    R.ipc("appgrid", "open"); time.sleep(1.5)
    AG = "obuntu-appgrid"
    tile = R.find(AG, apps[1][1])
    check("All apps: the grid shows the app's tile", tile is not None, apps[1][1])
    if tile:
        R.right_click(tile)
        R.shot("7-grid-tile-menu")
        gctx = lambda: R.ipc("appgrid", "ctx")      # noqa: E731
        check("All apps: a real right-click on a tile opens the same options", gctx().startswith("menu|0|Open;") and "Uninstall…" in gctx(), gctx())
        un = R.find(AG, "Uninstall")
        check("All apps: Uninstall… is in the menu", un is not None)
        if un:
            R.left_click(un); time.sleep(2.0)
            R.shot("8-grid-uninstall-confirm")
            check("All apps: Uninstall… asks first (nothing removed yet)", gctx().startswith("confirm|"), gctx())
            cancel = R.find(AG, "Cancel") or R.find(AG, "Back")
            if cancel:
                R.left_click(cancel); time.sleep(0.6)
            else:
                R.key("Return"); time.sleep(0.6)
            check("All apps: Cancel returns to the menu; the app is still listed", gctx().startswith("menu|") and apps[1][1] in R.ipc("appgrid", "rows"), gctx())
        R.key("Escape")
        other_tile = R.find(AG, apps[0][1])
        R.right_click(tile)
        gwin = R.windows()
        if other_tile:
            R.left_click(other_tile); time.sleep(1.0)
            check("All apps: a left-click elsewhere only dismisses (nothing launched, grid open)", gctx() == "closed" and R.ipc("appgrid", "state").startswith("true") and R.windows() == gwin, f"{gctx()} {R.windows()} vs {gwin}")
    R.ipc("appgrid", "close")

    json.dump(RESULTS, open(a.out / "report.json", "w"), indent=1)
    return 0 if all(r["ok"] for r in RESULTS) else 1


if __name__ == "__main__":
    sys.exit(main())
