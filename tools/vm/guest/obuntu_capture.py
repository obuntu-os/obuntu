#!/usr/bin/env python3
"""obuntu_capture: screenshots + AT-SPI labels from Obuntu's real desktop, INSIDE a throwaway datagen VM.

Runs in the guest built by tools/vm/obuntu_vm.py, against that guest's own Hyprland session (greetd
autologin of a generated demo user). The host copies this file and tools/datasets/gen_ui_grounding.py
into ~/datagen/ and runs:

    OBUNTU_DATAGEN_DISPOSABLE=1 python3 datagen/obuntu_capture.py --disposable-vm --out capture [--target 220]

It refuses to run anywhere else (gen_ui_grounding.in_disposable_vm(): SMBIOS product "obuntu-datagen-vm",
the seed's marker file, and a hypervisor), so it can never drive or screenshot a person's desktop.

For each state (Quickshell panels and menus, launcher searches, Thunar, a terminal, a browser on a local
page, rotated across themes) it saves:
  images/<id>.png          grim screenshot of the guest's screen
  a11y/<id>.json           AT-SPI elements: role, name, states, ext [x,y,w,h] and bbox [x1,y1,x2,y2] in
                           SCREEN pixels (window/layer-relative AT-SPI extents + the surface's position
                           from `hyprctl clients/layers`), surface, occluded
  baselines/<theme>.png    nothing open, same theme
  captures.json            the index gen_ui_grounding.py --build reads (records.jsonl is built on the host)
Demo data only: generated files in the demo user's home and a local web page on 127.0.0.1. No sign-ins.
"""
from __future__ import annotations

import argparse
import json
import os
import pathlib
import random
import re
import shutil
import subprocess
import sys
import time
from typing import Any

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import gen_ui_grounding as G  # noqa: E402  (copied next to this file)

W, H = G.W, G.H
QS_SYSTEM = "/usr/share/obuntu/quickshell/shell.qml"
MENU_JSON = "/usr/share/obuntu/menu/obuntu-menu.json"
THEMES_DIR = "/usr/share/obuntu/themes"
WEB_PORT = 8765
PANELS = ("audio", "network", "bluetooth", "power", "display", "perf", "calendar", "voice", "appearance",
          "tailscale", "share", "security", "session", "titlebars")
SEARCHES = ("wifi", "theme", "files", "terminal", "update", "bluetooth", "display", "voice", "screenshot",
            "browser", "keyboard", "printer")
LAYER_Z = {0: 0.0, 1: 1.0, 2: 10.0, 3: 11.0}  # background, bottom, (windows 2..3), top, overlay


# ------------------------------------------------------------------------------------------------ guard
def refusal(disposable_flag: bool) -> str:
    if not disposable_flag or os.environ.get("OBUNTU_DATAGEN_DISPOSABLE") != "1":
        return "needs --disposable-vm and OBUNTU_DATAGEN_DISPOSABLE=1 (throwaway datagen VM only)"
    if not G.in_disposable_vm():
        return ("refusing: this is not an obuntu_vm datagen VM (SMBIOS product, marker file and hypervisor "
                "must all match). Never run this on a real desktop.")
    return ""


# ------------------------------------------------------------------------------------------------ geometry
def match_surface(frame_wh: tuple[int, int], cands: list[dict[str, Any]], tol: int = 3) -> dict[str, Any] | None:
    """The one surface of this process whose size equals the AT-SPI frame's size (None if 0 or ambiguous)."""
    fw, fh = frame_wh
    hits = [c for c in cands if abs(c["w"] - fw) <= tol and abs(c["h"] - fh) <= tol]
    if len(hits) == 1:
        return hits[0]
    if len(hits) > 1:  # same size twice: only accept if they are all at the same place
        if len({(c["x"], c["y"]) for c in hits}) == 1:
            return hits[0]
    return None


def surfaces_from_hypr(clients: list[dict[str, Any]], layers: dict[str, Any], active_ws: set[int]) -> list[dict[str, Any]]:
    """Visible surfaces with screen rects and a stacking order (higher z = drawn on top)."""
    out: list[dict[str, Any]] = []
    for c in clients:
        if not c.get("mapped", True) or c.get("hidden") or (c.get("workspace") or {}).get("id") not in active_ws:
            continue
        x, y = c.get("at") or [0, 0]
        w, h = c.get("size") or [0, 0]
        fh = int(c.get("focusHistoryID", 50) or 0)
        z = (3.0 if c.get("floating") else 2.0) + (99 - min(fh, 99)) / 1000.0
        out.append({"kind": "window", "pid": int(c.get("pid", 0)), "x": int(x), "y": int(y), "w": int(w),
                    "h": int(h), "z": z, "name": c.get("class", ""), "address": c.get("address", "")})
    for mon in (layers or {}).values():
        for lvl, items in (mon.get("levels") or {}).items():
            for it in items:
                out.append({"kind": "layer", "pid": int(it.get("pid", 0)), "x": int(it["x"]), "y": int(it["y"]),
                            "w": int(it["w"]), "h": int(it["h"]), "z": LAYER_Z.get(int(lvl), 1.0),
                            "name": it.get("namespace", ""), "address": it.get("address", "")})
    return out


def center_in(rect: list[int], r: list[int]) -> bool:
    cx, cy = rect[0] + rect[2] / 2, rect[1] + rect[3] / 2
    return r[0] <= cx < r[0] + r[2] and r[1] <= cy < r[1] + r[3]


def mark_occlusion(elements: list[dict[str, Any]], surfaces: list[dict[str, Any]]) -> None:
    """An element is occluded when its centre lies under a surface drawn above its own. Windows occlude
    with their whole rect; layer surfaces (often transparent full-screen click-catchers) only with the
    union of their own visible elements."""
    occluders: list[tuple[float, list[int]]] = []
    for s in surfaces:
        if s["kind"] == "window":
            occluders.append((s["z"], [s["x"], s["y"], s["w"], s["h"]]))
        else:
            u = G.union([e["ext"] for e in elements if e.get("surface_id") == s["address"] and e.get("raw_showing")])
            if u:
                occluders.append((s["z"], u))
    for e in elements:
        e["occluded"] = any(z > e["z"] and center_in(e["ext"], r) for z, r in occluders)
        e["showing"] = bool(e.get("raw_showing")) and not e["occluded"]


def to_screen(ext: list[int], surface: dict[str, Any]) -> list[int]:
    return [ext[0] + surface["x"], ext[1] + surface["y"], ext[2], ext[3]]


# ------------------------------------------------------------------------------------------------ session
class Session:
    def __init__(self) -> None:
        uid = os.getuid()
        rt = pathlib.Path(f"/run/user/{uid}")
        hyprs = sorted((rt / "hypr").glob("*/.socket.sock"), key=lambda p: p.stat().st_mtime)
        if not hyprs:
            sys.exit("no Hyprland session of this user is running in the guest")
        sig = hyprs[-1].parent.name
        socks = sorted(p.name for p in rt.glob("wayland-*") if not p.name.endswith(".lock"))
        self.env = dict(os.environ, XDG_RUNTIME_DIR=str(rt), HYPRLAND_INSTANCE_SIGNATURE=sig,
                        WAYLAND_DISPLAY=socks[-1] if socks else "wayland-1",
                        DBUS_SESSION_BUS_ADDRESS=f"unix:path={rt}/bus", XDG_SESSION_TYPE="wayland",
                        QT_LINUX_ACCESSIBILITY_ALWAYS_ON="1", GNOME_ACCESSIBILITY="1", GTK_A11Y="atspi",
                        NO_AT_BRIDGE="0", LANG=os.environ.get("LANG") or "C.UTF-8")
        os.environ.update(self.env)
        user_qs = pathlib.Path.home() / ".config/quickshell/obuntu/shell.qml"
        self.qs = str(user_qs if user_qs.is_file() else QS_SYSTEM)
        self.started: list[subprocess.Popen] = []

    def run(self, *argv: str, timeout: float = 15) -> subprocess.CompletedProcess:
        try:
            return subprocess.run(list(argv), env=self.env, capture_output=True, text=True, timeout=timeout)
        except (subprocess.TimeoutExpired, OSError) as e:
            return subprocess.CompletedProcess(list(argv), 124, "", str(e))

    def hypr(self, *args: str) -> Any:
        r = self.run("hyprctl", "-j", *args)
        try:
            return json.loads(r.stdout or "null")
        except json.JSONDecodeError:
            return None

    def dispatch(self, *args: str) -> None:
        self.run("hyprctl", "dispatch", *args)

    def ipc(self, *args: str) -> bool:
        return self.run("qs", "-p", self.qs, "ipc", "call", *args, timeout=10).returncode == 0

    def ipc_targets(self) -> dict[str, set[str]]:
        out: dict[str, set[str]] = {}
        cur = None
        for line in self.run("qs", "-p", self.qs, "ipc", "show").stdout.splitlines():
            m = re.match(r"\s*target (\S+)", line)
            if m:
                cur = m.group(1)
                out[cur] = set()
                continue
            m = re.match(r"\s*function (\w+)\(", line)
            if m and cur:
                out[cur].add(m.group(1))
        return out

    def spawn(self, argv: list[str], env: dict[str, str] | None = None) -> subprocess.Popen:
        p = subprocess.Popen(argv, env=env or self.env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                             start_new_session=True)
        self.started.append(p)
        return p

    def stop_started(self) -> None:
        for p in self.started:  # only processes this script started, inside the guest
            if p.poll() is None:
                p.terminate()
        for p in self.started:
            try:
                p.wait(timeout=5)
            except subprocess.TimeoutExpired:
                p.kill()
        self.started = [p for p in self.started if p.poll() is None]


# ------------------------------------------------------------------------------------------------ AT-SPI
A11Y_ENV = {"QT_LINUX_ACCESSIBILITY_ALWAYS_ON": "1", "QT_ACCESSIBILITY": "1", "GTK_A11Y": "atspi",
            "GNOME_ACCESSIBILITY": "1", "NO_AT_BRIDGE": "0"}


def atspi_pids() -> set[int]:
    import gi
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi  # type: ignore
    d = Atspi.get_desktop(0)
    out = set()
    for i in range(d.get_child_count()):
        try:
            out.add(d.get_child_at_index(i).get_process_id())
        except Exception:
            continue
    return out


def enable_accessibility(sess: Session) -> bool:
    """Make the guest's Quickshell show up on the AT-SPI bus. Releases up to v1.3.0 start the session
    without the accessibility environment, so: flag the a11y bus as enabled, put the variables into
    Hyprland's exec environment, and restart the shell through Obuntu's own launcher if needed."""
    for prop in ("IsEnabled", "ScreenReaderEnabled"):
        sess.run("busctl", "--user", "set-property", "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Status", prop,
                 "b", "true")
    for k, v in A11Y_ENV.items():
        sess.run("hyprctl", "keyword", "env", f"{k},{v}")
    qs_pids = {int(x) for x in sess.run("pgrep", "-u", str(os.getuid()), "-x", "quickshell").stdout.split()}
    if qs_pids & atspi_pids():
        return True
    sess.dispatch("exec", "obuntu-shell-launcher")
    for _ in range(90):
        time.sleep(1)
        qs_pids = {int(x) for x in sess.run("pgrep", "-u", str(os.getuid()), "-x", "quickshell").stdout.split()}
        if qs_pids & atspi_pids() and "panel" in sess.ipc_targets():
            time.sleep(3)
            return True
    return False

def walk_atspi(sess: Session, surfaces: list[dict[str, Any]], max_nodes: int = 2500) -> list[dict[str, Any]]:
    import gi
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi  # type: ignore
    Atspi.set_timeout(800, 3000)
    desk = Atspi.get_desktop(0)
    out: list[dict[str, Any]] = []
    for i in range(desk.get_child_count()):
        try:
            app = desk.get_child_at_index(i)
            pid = app.get_process_id()
            app_name = app.get_name() or ""
        except Exception:
            continue
        cands = [s for s in surfaces if s["pid"] == pid]
        if not cands:
            continue
        budget = [max_nodes]
        for j in range(app.get_child_count()):
            try:
                top = app.get_child_at_index(j)
                st = top.get_state_set()
                if not st.contains(Atspi.StateType.SHOWING):
                    continue
                e = top.get_extents(Atspi.CoordType.WINDOW)
                fw, fh = e.width, e.height
            except Exception:
                continue
            surf = match_surface((fw, fh), cands)
            if not surf:
                continue
            _visit(Atspi, top, 0, surf, app_name, None, out, budget)
    return out


def _visit(Atspi: Any, node: Any, depth: int, surf: dict[str, Any], app_name: str, clip: list[int] | None,
           out: list[dict[str, Any]], budget: list[int]) -> None:
    if budget[0] <= 0 or depth > 45:
        return
    budget[0] -= 1
    try:
        role = node.get_role_name() or ""
        name = (node.get_name() or "").strip()
        if not name:
            try:
                name = (node.get_description() or "").strip()
            except Exception:
                pass
        st = node.get_state_set()
        states = sorted(s.value_nick for s in st.get_states())
        showing = st.contains(Atspi.StateType.SHOWING) and st.contains(Atspi.StateType.VISIBLE)
        ext = None
        if node.get_component_iface() is not None:
            e = node.get_extents(Atspi.CoordType.WINDOW)
            ext = to_screen([e.x, e.y, e.width, e.height], surf)
    except Exception:
        return
    if depth > 0 and "defunct" in states:
        return
    if depth > 0 and ext:
        x, y, w, h = ext
        out.append({"role": role, "name": name[:200], "states": states, "ext": ext, "bbox": [x, y, x + w, y + h],
                    "raw_showing": bool(showing), "showing": bool(showing), "frame": [0, 0, W, H], "clip": clip,
                    "depth": depth, "app": app_name, "surface": f"{surf['kind']}:{surf['name']}",
                    "surface_id": surf["address"], "z": surf["z"], "coords": "screen", "origin": "hyprctl-surface"})
        if w > 0 and h > 0 and role in ("list", "scroll pane", "viewport", "panel", "filler", "table", "tree",
                                        "page tab list", "dialog", "document web"):
            clip = G.intersect(clip, ext) if clip else ext
    if depth > 1 and not showing:
        return  # hidden subtree
    try:
        n = min(node.get_child_count(), 400)
    except Exception:
        n = 0
    for k in range(n):
        try:
            _visit(Atspi, node.get_child_at_index(k), depth + 1, surf, app_name, clip, out, budget)
        except Exception:
            continue


# ------------------------------------------------------------------------------------------------ demo data
WEB_PAGES = {
    "index.html": ("Team dashboard", """
<nav><a href="index.html">Dashboard</a> <a href="form.html">Sign up form</a> <a href="docs.html">Docs</a>
<a href="shop.html">Shop</a></nav>
<h1>Team dashboard</h1>
<section><h2>This week</h2><ul><li>Open tickets: 12</li><li>Releases: 2</li><li>Build status: passing</li></ul>
<button>Refresh</button> <button>Export CSV</button> <a href="docs.html">Read the guide</a></section>
<table><tr><th>Task</th><th>Owner</th><th>Status</th></tr><tr><td>Design review</td><td>Alex</td><td>Done</td></tr>
<tr><td>Fix login bug</td><td>Sam</td><td>In progress</td></tr><tr><td>Write release notes</td><td>Kim</td><td>Todo</td></tr></table>
"""),
    "form.html": ("Sign up", """
<nav><a href="index.html">Dashboard</a> <a href="form.html">Sign up form</a></nav>
<h1>Create an account</h1>
<form><label>Full name <input name="name" placeholder="Jane Example"></label><br>
<label>Email <input type="email" name="email" placeholder="jane@example.com"></label><br>
<label>Plan <select name="plan"><option>Free</option><option>Team</option><option>Enterprise</option></select></label><br>
<label><input type="checkbox" name="news"> Send me product news</label><br>
<label><input type="radio" name="size" checked> Just me</label> <label><input type="radio" name="size"> A team</label><br>
<label>About you <textarea name="bio"></textarea></label><br>
<button type="button">Create account</button> <button type="reset">Clear</button></form>
"""),
    "docs.html": ("Docs", """
<nav><a href="index.html">Dashboard</a> <a href="docs.html">Docs</a></nav>
<h1>Getting started</h1><p>Install the demo app, then open <b>Settings</b> and choose a theme.</p>
<h2>Keyboard shortcuts</h2><ul><li>Super+Space: launcher</li><li>Super+Return: terminal</li><li>Super+E: files</li></ul>
<details open><summary>Troubleshooting</summary><p>Restart the app and try again.</p></details>
<input type="search" placeholder="Search the docs"> <button>Search</button>
"""),
    "shop.html": ("Shop", """
<nav><a href="index.html">Dashboard</a> <a href="shop.html">Shop</a></nav>
<h1>Demo shop</h1>
<div><h3>Desk lamp</h3><p>$24.00</p><button>Add to cart</button></div>
<div><h3>Notebook</h3><p>$6.50</p><button>Add to cart</button></div>
<div><h3>Headphones</h3><p>$59.00</p><button>Add to cart</button></div>
<label>Quantity <input type="number" value="1" min="1"></label> <button>Checkout</button>
"""),
}


def write_demo_data(home: pathlib.Path, site: pathlib.Path) -> None:
    files = {
        "Documents/Project plan.md": "# Project plan\n\n- Kickoff\n- Prototype\n- Launch\n",
        "Documents/Meeting notes.txt": "Weekly sync\n- demo the new dock\n- review bug list\n",
        "Documents/Budget 2027.csv": "item,cost\nlaptops,4200\nsoftware,900\n",
        "Documents/Reports/Q3 summary.txt": "Q3 summary (demo data)\n",
        "Documents/Reports/Q4 forecast.txt": "Q4 forecast (demo data)\n",
        "Downloads/release-notes.txt": "Release notes (demo)\n",
        "Downloads/setup-guide.md": "# Setup guide\n",
        "Projects/demo-site/index.html": "<h1>Hello</h1>\n",
        "Projects/demo-site/style.css": "body { font-family: sans-serif; }\n",
        "Projects/demo-site/app.js": "console.log('demo');\n",
        "Projects/notes-app/README.md": "# Notes app\n",
        "Projects/notes-app/main.py": "print('hello')\n",
        "Music/Playlist.m3u": "#EXTM3U\n",
        "Videos/.keep": "",
    }
    for rel, text in files.items():
        p = home / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        if not p.exists():
            p.write_text(text)
    try:
        from PIL import Image, ImageDraw
        pics = home / "Pictures"
        pics.mkdir(exist_ok=True)
        for k, (nm, c1, c2) in enumerate((("Mountains", (40, 70, 120), (200, 220, 240)),
                                           ("Beach", (240, 200, 120), (60, 150, 200)),
                                           ("Forest", (20, 80, 40), (150, 200, 120)),
                                           ("City at night", (10, 10, 40), (250, 180, 60)))):
            p = pics / f"{nm}.png"
            if p.exists():
                continue
            im = Image.new("RGB", (640, 400), c1)
            d = ImageDraw.Draw(im)
            for yy in range(400):
                t = yy / 399
                d.line([(0, yy), (640, yy)], fill=tuple(int(a + (b - a) * t) for a, b in zip(c1, c2)))
            d.ellipse([400 - k * 60, 60, 480 - k * 60, 140], fill=(255, 240, 200))
            im.save(p)
    except Exception:
        pass
    site.mkdir(parents=True, exist_ok=True)
    css = ("body{font-family:sans-serif;margin:24px;max-width:900px} nav a{margin-right:14px} "
           "table{border-collapse:collapse} td,th{border:1px solid #999;padding:4px 10px} "
           "input,select,textarea{margin:6px} div{border:1px solid #ccc;padding:8px;margin:8px 0}")
    for fn, (title, body) in WEB_PAGES.items():
        (site / fn).write_text(f"<!doctype html><html lang=en><head><meta charset=utf-8><title>{title}</title>"
                               f"<style>{css}</style></head><body>{body}</body></html>\n")


# ------------------------------------------------------------------------------------------------ scenes
def find_first(*names: str) -> str:
    for n in names:
        if shutil.which(n):
            return n
    return ""


def build_scenes(sess: Session, home: pathlib.Path, browser: str, terminal: str, rng: random.Random) -> list[dict[str, Any]]:
    tg = sess.ipc_targets()
    sc: list[dict[str, Any]] = []
    if "panel" in tg:
        for p in PANELS:
            sc.append({"name": f"panel-{p}", "kind": "shell", "open": ["panel", "open", p], "close": ["panel", "close"]})
    if "launcher" in tg:
        try:
            menus = list(json.loads(pathlib.Path(MENU_JSON).read_text()).get("menus") or {})
        except (OSError, ValueError):
            menus = ["root"]
        for m in menus:
            sc.append({"name": f"menu-{m}", "kind": "shell", "open": ["launcher", "open", m],
                       "close": ["launcher", "close"]})
        if "search" in tg["launcher"]:
            for q in SEARCHES:
                sc.append({"name": f"search-{q}", "kind": "shell", "open": ["launcher", "search", q],
                           "close": ["launcher", "close"]})
    for t, close in (("pilot", "close"), ("notifications", "toggle"), ("barsettings", "close"),
                     ("shortcuts", "close")):
        if t in tg and "open" in tg[t]:
            sc.append({"name": t, "kind": "shell", "open": [t, "open"],
                       "close": [t, close if close in tg[t] else "toggle"]})
    if "form" in tg and "ask" in tg["form"]:
        for k, (title, val) in enumerate((("Rename file", "Project plan.md"), ("New folder", "Holiday photos"))):
            sc.append({"name": f"form-{k}", "kind": "shell", "open": ["form", "ask", json.dumps({
                "title": title, "fields": [{"id": "name", "label": "Name", "value": val},
                                           {"id": "keep", "label": "Keep a copy", "type": "toggle"}]})],
                       "close": ["form", "cancel"]})
    # apps
    if shutil.which("thunar"):
        for d in ("", "Documents", "Documents/Reports", "Pictures", "Projects/demo-site", "Downloads"):
            sc.append({"name": "files-" + (d.replace("/", "-").lower() or "home"), "kind": "app",
                       "argv": ["thunar", str(home / d)]})
    if terminal:
        for k, cmd in enumerate(("ls -la ~/Documents", "uname -a; df -h /", "ls ~/Projects/demo-site; cat ~/Documents/'Project plan.md'")):
            argv = {"ghostty": ["ghostty", "-e", "bash", "-c", f"{cmd}; exec bash"],
                    "foot": ["foot", "bash", "-c", f"{cmd}; exec bash"]}.get(terminal) or [terminal]
            sc.append({"name": f"terminal-{k}", "kind": "app", "argv": argv})
    if browser:
        for page in WEB_PAGES:
            sc.append({"name": f"browser-{page.split('.')[0]}", "kind": "app", "settle": 6.0,
                       "argv": browser_argv(browser, home, f"http://127.0.0.1:{WEB_PORT}/{page}")})
    if shutil.which("thunar") and terminal:
        sc.append({"name": "files+terminal", "kind": "app", "multi": [["thunar", str(home / "Documents")],
                   {"ghostty": ["ghostty"], "foot": ["foot"]}.get(terminal, [terminal])]})
    return sc


def browser_argv(browser: str, home: pathlib.Path, url: str) -> list[str]:
    prof = home / ".cache/obuntu-datagen-browser"
    if browser in ("brave-browser", "brave", "chromium", "chromium-browser", "google-chrome"):
        return [browser, "--force-renderer-accessibility", "--no-first-run", "--no-default-browser-check",
                "--password-store=basic", f"--user-data-dir={prof}", "--disable-sync", "--hide-crash-restore-bubble",
                "--new-window", url]
    return [browser, "--new-instance", "--profile", str(prof), url]  # firefox / zen


# ------------------------------------------------------------------------------------------------ capture
def theme_names() -> list[str]:
    base = pathlib.Path(THEMES_DIR)
    return sorted(p.name for p in base.iterdir() if (p / "colors.toml").is_file()) if base.is_dir() else []


def wait_new_windows(sess: Session, before: set[str], n: int, timeout: float) -> list[dict[str, Any]]:
    end = time.time() + timeout
    new: list[dict[str, Any]] = []
    while time.time() < end:
        cl = sess.hypr("clients") or []
        new = [c for c in cl if c.get("address") not in before and c.get("mapped", True)]
        if len(new) >= n:
            return new
        time.sleep(0.4)
    return new


def close_new(sess: Session, before: set[str], keep: subprocess.Popen | None) -> None:
    """Close the windows a scene opened, then stop the processes it started (never `keep`). Browsers keep
    running after their window closes and would reuse that instance next time, so the datagen browser
    profile's processes are stopped too (guest only)."""
    for c in (sess.hypr("clients") or []):
        if c.get("address") not in before:
            sess.dispatch("closewindow", f"address:{c['address']}")
    end = time.time() + 8
    while time.time() < end and any(c.get("address") not in before for c in (sess.hypr("clients") or [])):
        time.sleep(0.3)
    sess.run("pkill", "-u", str(os.getuid()), "-f", "obuntu-datagen-browser")
    time.sleep(0.5)
    for p in sess.started:
        if p is not keep and p.poll() is None:
            p.terminate()
    for p in sess.started:
        if p is not keep:
            try:
                p.wait(timeout=5)
            except subprocess.TimeoutExpired:
                p.kill()
    sess.started = [p for p in sess.started if p is keep or p.poll() is None]


def snapshot(sess: Session, out: pathlib.Path, cid: str) -> tuple[bool, list[dict[str, Any]]]:
    img = out / "images" / f"{cid}.png"
    if sess.run("grim", str(img), timeout=30).returncode != 0:
        return False, []
    mons = sess.hypr("monitors") or []
    active = {int((m.get("activeWorkspace") or {}).get("id", 1)) for m in mons}
    surfaces = surfaces_from_hypr(sess.hypr("clients") or [], sess.hypr("layers") or {}, active)
    try:
        els = walk_atspi(sess, surfaces)
    except Exception as e:  # a11y bus hiccup: keep the screenshot, record the error
        sys.stderr.write(f"atspi walk failed for {cid}: {e}\n")
        els = []
    mark_occlusion(els, surfaces)
    for e in els:
        e.pop("surface_id", None)
        e.pop("raw_showing", None)
    return True, els


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--disposable-vm", action="store_true")
    ap.add_argument("--out", required=True)
    ap.add_argument("--target", type=int, default=220, help="stop after this many screenshots")
    ap.add_argument("--themes", type=int, default=4)
    ap.add_argument("--seed", type=int, default=7)
    ap.add_argument("--settle", type=float, default=1.5)
    ap.add_argument("--only", default="", help="regex: only scenes whose name matches (debugging)")
    a = ap.parse_args(argv)
    why = refusal(a.disposable_vm)
    if why:
        sys.exit(why)
    rng = random.Random(a.seed)
    sess = Session()
    home = pathlib.Path.home()
    out = (home / a.out) if not os.path.isabs(a.out) else pathlib.Path(a.out)
    for d in ("images", "a11y", "baselines"):
        (out / d).mkdir(parents=True, exist_ok=True)
    site = home / "datagen" / "site"
    write_demo_data(home, site)
    # the session must not blank or lock mid-run (guest only)
    idle = sess.run("pgrep", "-u", str(os.getuid()), "-x", "hypridle").stdout.split()
    for pid in idle:
        sess.run("kill", pid)
    if not enable_accessibility(sess):
        sys.stderr.write("warning: Quickshell is not on the AT-SPI bus; shell scenes will have no labels\n")
    # first-login windows (Obuntu's Welcome screen) would cover every scene: close them once
    close_new(sess, set(), None)
    web_argv = [sys.executable, "-m", "http.server", str(WEB_PORT), "--bind", "127.0.0.1", "--directory", str(site)]
    web = sess.spawn(web_argv)
    browser = find_first("brave-browser", "chromium", "chromium-browser", "firefox", "zen")
    terminal = find_first("ghostty", "foot")
    all_themes = theme_names()
    themes = rng.sample(all_themes, min(a.themes, len(all_themes))) if all_themes else ["default"]
    scenes = build_scenes(sess, home, browser, terminal, rng)
    if a.only:
        scenes = [x for x in scenes if re.search(a.only, x["name"])]
    t_start = time.time()
    captures: list[dict[str, Any]] = []
    timings: list[float] = []
    skipped: list[str] = []
    per_theme = max(1, -(-a.target // max(1, len(themes))))
    order = []
    for ti, th in enumerate(themes):
        s = scenes[:]
        rng.shuffle(s)
        order += [(th, x) for x in s[:per_theme]]
    cur = None
    base_hash: dict[str, str] = {}
    for th, sc in order:
        if len(captures) >= a.target:
            break
        if th != cur:
            if th != "default":
                sess.run("obuntu-theme-set", th, timeout=60)
                time.sleep(3)
            cur = th
            bp = out / "baselines" / f"{th}.png"
            sess.run("grim", str(bp), timeout=30)
            base_hash[th] = G_hash(bp)
        t0 = time.time()
        cid = f"{len(captures):04d}-{th}-{sc['name']}"[:120]
        before = {c.get("address") for c in (sess.hypr("clients") or [])}
        opened: list[dict[str, Any]] = []
        if sc["kind"] == "shell":
            if not sess.ipc(*sc["open"]):
                skipped.append(sc["name"])
                continue
            time.sleep(a.settle)
        else:
            if web.poll() is not None:  # the local page must be served before a browser scene
                web = sess.spawn(web_argv)
                time.sleep(1)
            # the browser is stopped between scenes; without this it reopens every earlier page as tabs
            shutil.rmtree(home / ".cache/obuntu-datagen-browser/Default/Sessions", ignore_errors=True)
            argvs = sc.get("multi") or [sc["argv"]]
            for av in argvs:
                sess.spawn(av)
                time.sleep(0.8)
            opened = wait_new_windows(sess, before, len(argvs), 25)
            if not opened:
                skipped.append(sc["name"] + " (no window)")
                close_new(sess, before, web)
                continue
            time.sleep(sc.get("settle", 2.5))
        ok, els = snapshot(sess, out, cid)
        unchanged = ok and G_hash(out / "images" / f"{cid}.png") == base_hash.get(th)
        if ok and not unchanged:
            (out / "a11y" / f"{cid}.json").write_text(json.dumps(els, ensure_ascii=False))
            captures.append({"scene": cid, "theme": th, "image": f"images/{cid}.png", "a11y": f"a11y/{cid}.json",
                             "baseline": f"baselines/{th}.png", "kind": sc["kind"],
                             "elements": len(els), "seconds": round(time.time() - t0, 2)})
            timings.append(time.time() - t0)
        else:
            (out / "images" / f"{cid}.png").unlink(missing_ok=True)
            skipped.append(sc["name"] + (" (no visible change)" if unchanged else " (grim failed)"))
        # close what this scene opened
        if sc["kind"] == "shell":
            sess.ipc(*sc["close"])
        else:
            close_new(sess, before, web)
        time.sleep(0.4)
        print(f"[{len(captures)}/{a.target}] {cid}: {len(els)} elements, {time.time() - t0:.1f}s", flush=True)
    sess.stop_started()
    mons = sess.hypr("monitors") or [{}]
    (out / "captures.json").write_text(json.dumps({
        "captures": captures, "resolution": [W, H],
        "source": "obuntu-vm", "renderer_tag": "hyprland-vm-virtio-gpu-llvmpipe",
        "renderer": {"compositor": "Hyprland (guest)", "gpu": "virtio-gpu-pci, no virgl (software GL in guest)"},
        "guest": {"monitor": {k: mons[0].get(k) for k in ("name", "width", "height", "scale")},
                  "browser": browser, "terminal": terminal, "themes": themes,
                  "hyprland": (sess.run("hyprctl", "version", "-j").stdout or "")[:400]},
        "skipped": skipped,
        "timing": {"total_seconds": round(time.time() - t_start, 1), "screenshots": len(captures),
                   "mean_seconds_per_screenshot": round(sum(timings) / max(1, len(timings)), 2)},
        "generated": time.strftime("%Y-%m-%dT%H:%M:%S"),
        "data": "demo only: throwaway VM, generated demo user and files, local web page, no sign-ins",
    }, indent=1))
    print(json.dumps({"screenshots": len(captures), "skipped": len(skipped)}))
    return 0 if captures else 6


def G_hash(p: pathlib.Path) -> str:
    import hashlib
    try:
        from PIL import Image
        return hashlib.sha1(Image.open(p).convert("RGB").resize((240, 135)).tobytes()).hexdigest()
    except Exception:
        return ""


if __name__ == "__main__":
    sys.exit(main())
