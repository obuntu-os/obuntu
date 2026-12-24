"""Unit tests for multi-layout window management (Freedom / Stacked / Tiling / Master)
and overlay-first Obuntu surfaces.

Run: cd overlay/usr/local/lib/obuntu && python3 -m unittest -q desktop.window_layout_tests
"""
from __future__ import annotations

import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import importlib.machinery
import importlib.util
import io
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stdout

LIB = pathlib.Path(__file__).resolve().parents[1]  # .../overlay/usr/local/lib/obuntu
ROOT = LIB.parents[4]
SHARE = ROOT / "overlay/usr/share/obuntu"
BIN = ROOT / "overlay/usr/local/bin"
INIT_USER = LIB / "sh/init-user.sh"

sys.path.insert(0, str(LIB))
from desktop import hotkeys as hk  # noqa: E402
from desktop import window_layout as wl  # noqa: E402
from system import agent_api as agent_api  # noqa: E402


def load_obuntu_window():
    path = BIN / "obuntu-window"
    loader = importlib.machinery.SourceFileLoader("obuntu_window_mod", str(path))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


class LayoutConfigTests(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="obuntu-layout-test-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.old_env = {k: os.environ.get(k) for k in ("HOME", "XDG_CONFIG_HOME", "XDG_RUNTIME_DIR", "HYPRLAND_INSTANCE_SIGNATURE")}
        os.environ["HOME"] = str(self.tmp)
        os.environ["XDG_CONFIG_HOME"] = str(self.tmp / "config")
        os.environ["XDG_RUNTIME_DIR"] = str(self.tmp / "run")
        os.environ.pop("HYPRLAND_INSTANCE_SIGNATURE", None)
        (self.tmp / "run").mkdir(parents=True, exist_ok=True)
        self.addCleanup(self._restore_env)

    def _restore_env(self):
        for k, v in self.old_env.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v

    def test_render_all_four_layouts(self):
        freedom = wl.render_layout_conf("freedom")
        self.assertIn("# obuntu-layout: freedom", freedom)
        self.assertIn("name = obuntu-layout-freedom", freedom)
        self.assertIn("float = on", freedom)
        self.assertIn("center = on", freedom)
        self.assertIn("match:float = false", freedom)
        self.assertIn("match:fullscreen = false", freedom)
        self.assertIn("auto_group = false", freedom)

        stacked = wl.render_layout_conf("stacked")
        self.assertIn("# obuntu-layout: stacked", stacked)
        self.assertIn("auto_group = true", stacked)
        self.assertIn("groupbar {", stacked)
        self.assertIn("col.active = $ubu_accent", stacked)
        self.assertIn("col.inactive = $ubu_surface", stacked)
        self.assertIn("text_color = $ubu_fg", stacked)
        self.assertIn("text_color_inactive = $ubu_muted", stacked)
        self.assertIn("group = set", stacked)

        tiling = wl.render_layout_conf("tiling")
        self.assertIn("# obuntu-layout: tiling", tiling)
        self.assertIn("layout = dwindle", tiling)
        self.assertIn("auto_group = false", tiling)
        self.assertNotIn("obuntu-layout-freedom", tiling)

        master = wl.render_layout_conf("master")
        self.assertIn("# obuntu-layout: master", master)
        self.assertIn("layout = master", master)
        self.assertIn("auto_group = false", master)

    def test_round_trip_write_read_and_aliases(self):
        for mode in wl.LAYOUTS:
            p = wl.write_layout_conf(mode)
            self.assertTrue(p.is_file())
            self.assertEqual(wl.read_layout(p), mode)

        self.assertEqual(wl.normalize_layout("floating"), "freedom")
        self.assertEqual(wl.normalize_layout("overlay"), "freedom")
        self.assertEqual(wl.normalize_layout("tabbed"), "stacked")
        self.assertEqual(wl.normalize_layout("dwindle"), "tiling")
        with self.assertRaises(ValueError):
            wl.normalize_layout("nonexistent-mode")

    def test_cycle_order(self):
        cur = "freedom"
        seen = [cur]
        for _ in range(4):
            cur = wl.next_layout(cur)
            seen.append(cur)
        self.assertEqual(seen, ["freedom", "stacked", "tiling", "master", "freedom"])

    def test_cli_status_json_and_cycle(self):
        w = load_obuntu_window()
        buf = io.StringIO()
        with redirect_stdout(buf):
            rc = w.main(["layout", "status", "--json"])
        self.assertEqual(rc, 0)
        data = json.loads(buf.getvalue())
        self.assertEqual(data["layout"], "tiling")
        self.assertEqual([x["id"] for x in data["layouts"]], ["freedom", "stacked", "tiling", "master"])

        buf = io.StringIO()
        with redirect_stdout(buf):
            rc = w.main(["layout", "freedom", "--quiet", "--json"])
        self.assertEqual(rc, 0)
        res = json.loads(buf.getvalue())
        self.assertEqual(res["layout"], "freedom")
        self.assertEqual(res["previous"], "tiling")
        self.assertEqual(wl.read_layout(), "freedom")

        buf = io.StringIO()
        with redirect_stdout(buf):
            rc = w.main(["layout", "cycle", "--quiet", "--json"])
        self.assertEqual(rc, 0)
        self.assertEqual(json.loads(buf.getvalue())["layout"], "stacked")

        self.assertEqual(w.main(["layout", "bogus", "--quiet"]), 2)

    def test_ensure_source_line_inserts_before_windowrules_and_is_idempotent(self):
        hc = self.tmp / "config/hypr/hyprland.conf"
        hc.parent.mkdir(parents=True, exist_ok=True)
        hc.write_text(
            "source = /usr/share/obuntu/hypr/input.conf\n"
            "source = /usr/share/obuntu/hypr/windowrules.conf\n"
            "source = ~/.config/hypr/user.conf\n"
        )
        self.assertTrue(wl.ensure_source_line(hc))
        lines = hc.read_text().splitlines()
        self.assertIn(wl.SOURCE_LINE, lines)
        self.assertLess(lines.index(wl.SOURCE_LINE), lines.index("source = /usr/share/obuntu/hypr/windowrules.conf"))
        self.assertFalse(wl.ensure_source_line(hc))

    def test_init_user_creates_window_layout_conf_safely(self):
        script = INIT_USER.read_text()
        self.assertIn("window-layout.conf", script)
        self.assertIn("obuntu-window layout write", script)
        # Execute the exact fallback snippet in a clean temp config dir
        cfg = self.tmp / "fresh-cfg"
        cmd = (
            f'CFG="{cfg}"; '
            'if [[ ! -f "${CFG}/obuntu/window-layout.conf" ]]; then '
            'mkdir -p "${CFG}/obuntu"; '
            'printf "# obuntu-layout: tiling\\ngeneral {\\n    layout = dwindle\\n}\\n" > "${CFG}/obuntu/window-layout.conf"; '
            'fi'
        )
        r = subprocess.run(["bash", "-c", cmd], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        p = cfg / "obuntu/window-layout.conf"
        self.assertTrue(p.is_file())
        self.assertEqual(wl.read_layout(p), "tiling")

    def test_shipped_hyprland_conf_sources_window_layout_before_windowrules(self):
        txt = (SHARE / "hypr/hyprland.conf").read_text()
        lines = txt.splitlines()
        self.assertIn(wl.SOURCE_LINE, lines)
        self.assertLess(
            lines.index(wl.SOURCE_LINE),
            lines.index("source = /usr/share/obuntu/hypr/windowrules.conf"),
        )


class SnapAndLiveSwitchTests(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="obuntu-snap-test-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)

    def test_snap_rect_calculations(self):
        area = (100, 40, 1920, 1000)  # monitor at x=100 with 40px top bar
        lx, ly, lw, lh = wl.compute_snap_rect(area, "left", gap=8)
        rx, ry, rw, rh = wl.compute_snap_rect(area, "right", gap=8)
        mx, my, mw, mh = wl.compute_snap_rect(area, "maximize", gap=8)
        cx, cy, cw, ch = wl.compute_snap_rect(area, "center", gap=8)

        # Left and right halves never overlap and sit cleanly inside usable area
        self.assertEqual((lx, ly), (108, 48))
        self.assertEqual(lh, 984)
        self.assertEqual(ry, 48)
        self.assertEqual(rh, 984)
        self.assertEqual(lx + lw + 8, rx)
        self.assertEqual(rx + rw + 8, 100 + 1920)

        # Maximize covers full usable area minus gap
        self.assertEqual((mx, my, mw, mh), (108, 48, 1904, 984))

        # Center is balanced horizontally & vertically inside usable area
        self.assertGreater(cw, 900)
        self.assertLess(cw, mw)
        self.assertAlmostEqual((cx - 100) + cw / 2, 1920 / 2, delta=2)
        self.assertAlmostEqual((cy - 40) + ch / 2, 1000 / 2, delta=2)

        with self.assertRaises(ValueError):
            wl.compute_snap_rect(area, "diagonal")

    def test_active_titlebar_height_and_snap_rect_titlebar_inset(self):
        cfg_dir = self.tmp / "tb-cfg"
        cfg_dir.mkdir(parents=True, exist_ok=True)
        tb_json = cfg_dir / "titlebars.json"
        tb_conf = cfg_dir / "titlebars.conf"

        # Missing config -> 0
        self.assertEqual(wl.active_titlebar_height({"floating": True, "class": "com.mitchellh.ghostty"}, tb_json), 0)

        # JSON sizes: small=22, normal=26, large=32
        for sz, expected in (("small", 22), ("normal", 26), ("large", 32)):
            tb_json.write_text(json.dumps({"enabled": True, "mode": "floating", "size": sz}), encoding="utf-8")
            self.assertEqual(wl.active_titlebar_height({"floating": True, "class": "com.mitchellh.ghostty"}, tb_json), expected)

        # Mode=floating excludes tiled windows; grouped windows & no-titlebar classes always return 0
        tb_json.write_text(json.dumps({"enabled": True, "mode": "floating", "size": "small"}), encoding="utf-8")
        self.assertEqual(wl.active_titlebar_height({"floating": False, "class": "com.mitchellh.ghostty"}, tb_json), 0)
        self.assertEqual(wl.active_titlebar_height({"floating": True, "grouped": ["0x1", "0x2"], "class": "com.mitchellh.ghostty"}, tb_json), 0)
        self.assertEqual(wl.active_titlebar_height({"floating": True, "class": "dev.obuntu.float"}, tb_json), 0)

        # Mode=all includes tiled; mode=off or enabled=false returns 0
        tb_json.write_text(json.dumps({"enabled": True, "mode": "all", "size": "normal"}), encoding="utf-8")
        self.assertEqual(wl.active_titlebar_height({"floating": False, "class": "com.mitchellh.ghostty"}, tb_json), 26)
        tb_json.write_text(json.dumps({"enabled": True, "mode": "off", "size": "normal"}), encoding="utf-8")
        self.assertEqual(wl.active_titlebar_height({"floating": True, "class": "com.mitchellh.ghostty"}, tb_json), 0)

        # Fallback to titlebars.conf when titlebars.json is absent
        tb_json.unlink()
        tb_conf.write_text("plugin {\n  hyprbars {\n    enabled = true\n    bar_height = 22\n  }\n}\n# obuntu-no-titlebar-tiled\n", encoding="utf-8")
        self.assertEqual(wl.active_titlebar_height({"floating": True, "class": "ladybird"}, tb_json), 22)
        self.assertEqual(wl.active_titlebar_height({"floating": False, "class": "ladybird"}, tb_json), 0)

        # Geometry math: eDP-1 (1920x1200, reserved=[0,24,0,48] -> usable=(0,24,1920,1128), gap=8, tb=22)
        area = (0, 24, 1920, 1128)
        lx, ly, lw, lh = wl.compute_snap_rect(area, "left", gap=8, titlebar_h=22)
        # Visual outer top is ly - 22 = 32 (8px below 24px TopBar); visual bottom is ly + lh = 1144 (8px above dock)
        self.assertEqual((lx, ly, lw, lh), (8, 54, 948, 1090))
        self.assertEqual(ly - 22, 32)
        self.assertEqual(ly + lh, 1144)

        # Top-left and bottom-left quarters never collide (bottom-left's titlebar stays strictly below top-left's bottom + gap)
        tlx, tly, tlw, tlh = wl.compute_snap_rect(area, "top-left", gap=8, titlebar_h=22)
        blx, bly, blw, blh = wl.compute_snap_rect(area, "bottom-left", gap=8, titlebar_h=22)
        self.assertEqual(tly - 22, 32)
        self.assertEqual(bly - 22, tly + tlh + 8)
        self.assertEqual(bly + blh, 1144)

    def test_obuntu_window_snap_dispatches(self):
        w = load_obuntu_window()
        calls = []
        win = {
            "address": "0xabc",
            "monitor": 0,
            "floating": False,
            "fullscreen": False,
            "grouped": ["0xabc", "0xdef"],
        }
        mons = [{"id": 0, "focused": True, "x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "reserved": [0, 32, 0, 48]}]
        w.hj = lambda what: win if what == "activewindow" else (mons if what == "monitors" else [win])
        w.disp = lambda *a: calls.append(a)

        self.assertEqual(w.snap("left"), 0)
        self.assertIn(("moveoutofgroup",), calls)
        self.assertIn(("setfloating", "address:0xabc"), calls)
        resize = [a for a in calls if a[0] == "resizewindowpixel"]
        move = [a for a in calls if a[0] == "movewindowpixel"]
        self.assertEqual(len(resize), 1)
        self.assertEqual(len(move), 1)
        self.assertIn("exact 948 984,address:0xabc", resize[0][1])
        self.assertIn("exact 8 40,address:0xabc", move[0][1])

    def test_live_switch_freedom_and_back_preserves_user_floats(self):
        dispatches = []
        keywords = []
        reloads = []
        mons = [{"id": 0, "focused": True, "x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0,
                 "reserved": [0, 32, 0, 48], "activeWorkspace": {"id": 1, "name": "1"}}]
        clients = [
            {"address": "0x1", "monitor": 0, "workspace": {"id": 1}, "floating": False, "pinned": False,
             "mapped": True, "focusHistoryID": 0, "at": [10, 40], "grouped": []},
            {"address": "0x2", "monitor": 0, "workspace": {"id": 1}, "floating": False, "pinned": False,
             "mapped": True, "focusHistoryID": 1, "at": [970, 40], "grouped": []},
            {"address": "0xpip", "monitor": 0, "workspace": {"id": 1}, "floating": True, "pinned": True,
             "mapped": True, "focusHistoryID": 2, "at": [1200, 700], "grouped": []},
        ]
        state_file = self.tmp / "layout-state.json"

        wl.apply_layout_live(
            "freedom", "tiling",
            hj=lambda what: mons if what == "monitors" else clients,
            disp=lambda *a: dispatches.append(a),
            reload_fn=lambda: reloads.append(1),
            keyword_fn=lambda k, v: keywords.append((k, v)),
            state_path=state_file,
        )
        self.assertEqual(len(reloads), 1)
        self.assertIn(("setfloating", "address:0x1"), dispatches)
        self.assertIn(("setfloating", "address:0x2"), dispatches)
        self.assertNotIn(("setfloating", "address:0xpip"), dispatches)
        # Simulate both windows now floating
        clients[0]["floating"] = True
        clients[1]["floating"] = True
        dispatches.clear()

        wl.apply_layout_live(
            "master", "freedom",
            hj=lambda what: mons if what == "monitors" else clients,
            disp=lambda *a: dispatches.append(a),
            reload_fn=lambda: reloads.append(1),
            keyword_fn=lambda k, v: keywords.append((k, v)),
            state_path=state_file,
        )
        self.assertIn(("settiled", "address:0x1"), dispatches)
        self.assertIn(("settiled", "address:0x2"), dispatches)
        self.assertNotIn(("settiled", "address:0xpip"), dispatches)
        self.assertIn(("general:layout", "master"), keywords)

    def test_live_switch_stacked_groups_and_ungroups_on_exit(self):
        dispatches = []
        keywords = []
        mons = [{"id": 0, "focused": True, "x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0,
                 "reserved": [0, 32, 0, 48], "activeWorkspace": {"id": 1, "name": "1"}}]
        clients = [
            {"address": "0x1", "monitor": 0, "workspace": {"id": 1}, "floating": False, "mapped": True,
             "at": [10, 40], "grouped": []},
            {"address": "0x2", "monitor": 0, "workspace": {"id": 1}, "floating": False, "mapped": True,
             "at": [970, 40], "grouped": []},
        ]
        state_file = self.tmp / "layout-state-stacked.json"

        wl.apply_layout_live(
            "stacked", "tiling",
            hj=lambda what: mons if what == "monitors" else clients,
            disp=lambda *a: dispatches.append(a),
            reload_fn=lambda: None,
            keyword_fn=lambda k, v: keywords.append((k, v)),
            state_path=state_file,
        )
        self.assertIn(("group:auto_group", "true"), keywords)
        self.assertIn(("togglegroup",), dispatches)
        self.assertIn(("moveintogroup", "l"), dispatches)

        # Now leave stacked back to tiling: should dissolve the group
        clients[0]["grouped"] = ["0x1", "0x2"]
        clients[1]["grouped"] = ["0x1", "0x2"]
        dispatches.clear()
        keywords.clear()
        wl.apply_layout_live(
            "tiling", "stacked",
            hj=lambda what: mons if what == "monitors" else clients,
            disp=lambda *a: dispatches.append(a),
            reload_fn=lambda: None,
            keyword_fn=lambda k, v: keywords.append((k, v)),
            state_path=state_file,
        )
        self.assertIn(("group:auto_group", "false"), keywords)
        self.assertIn(("general:layout", "dwindle"), keywords)
        self.assertEqual(dispatches.count(("togglegroup",)), 1)


class FloatNewWindowTests(unittest.TestCase):
    MON = [{"id": 0, "x": 0, "y": 0, "width": 1920, "height": 1200, "scale": 1.25, "reserved": [0, 24, 0, 48], "focused": True}]

    def run_for(self, **new):
        ws = {"id": 8}
        clients = [{"address": "0xa", "workspace": ws, "floating": True, "monitor": 0},
                   {"address": "0xb", "workspace": ws, "floating": False, "monitor": 0, **new}]
        calls = []
        placed = wl.float_new_window("0xb", hj=lambda what: {"clients": clients, "monitors": self.MON}[what],
                                     disp=lambda *a: calls.append(a))
        return placed, calls

    def test_new_window_fits_between_top_bar_and_dock(self):
        placed, calls = self.run_for()
        self.assertTrue(placed)
        self.assertEqual([c[0] for c in calls], ["setfloating", "resizewindowpixel", "movewindowpixel"])
        w, h = map(int, calls[1][1].split(",")[0].split()[1:])
        x, y = map(int, calls[2][1].split(",")[0].split()[1:])
        self.assertTrue(x >= 0 and y >= 24 and x + w <= 1536 and y + h <= 912, (x, y, w, h))

    def test_dialogs_and_closed_windows_are_left_alone(self):
        self.assertEqual(self.run_for(floating=True), (False, []))
        self.assertEqual(self.run_for(address="0xgone"), (False, []))


class BindingsAndWindowRulesAuditTests(unittest.TestCase):
    def test_zero_duplicate_or_conflicting_hyprland_keybindings(self):
        text = (SHARE / "hypr/bindings.conf").read_text()
        vars_map = {"mod": "SUPER"}
        submap = ""
        seen: dict[tuple[str, int, str, bool, bool], list[str]] = {}
        for lineno, raw in enumerate(text.splitlines(), 1):
            ln = raw.strip()
            if not ln or ln.startswith("#"):
                continue
            vm = re.match(r"^\$([A-Za-z0-9_]+)\s*=\s*(.+)$", ln)
            if vm:
                vars_map[vm.group(1)] = vm.group(2).split("#", 1)[0].strip()
                continue
            sm = re.match(r"^submap\s*=\s*(.+)$", ln)
            if sm:
                v = sm.group(1).split("#", 1)[0].strip()
                submap = "" if v == "reset" else v
                continue
            bm = re.match(r"^bind([a-z]*)\s*=\s*([^,]*),\s*([^,]+),\s*(.+)$", ln)
            if not bm:
                continue
            flags, mod_raw, key_raw = bm.group(1), bm.group(2).strip(), bm.group(3).strip()
            mods = hk.parse_mods(mod_raw, vars_map)
            is_release = "r" in flags
            is_mouse = "m" in flags
            combo_key = (submap, mods, key_raw.lower(), is_release, is_mouse)
            seen.setdefault(combo_key, []).append(f"L{lineno}: {ln}")

        duplicates = {k: v for k, v in seen.items() if len(v) > 1}
        self.assertEqual(duplicates, {}, f"Conflicting bindings in bindings.conf: {duplicates}")

        # Verify expected layout, snap, and group bindings are present
        for expected in (
            "obuntu-toggle layout",
            "obuntu-window snap left",
            "obuntu-window snap right",
            "obuntu-window snap maximize",
            "obuntu-window snap center",
            "togglegroup",
            "changegroupactive, f",
        ):
            self.assertIn(expected, text, expected)

    def test_windowrules_overlay_first_obuntu_surfaces(self):
        rules_text = (SHARE / "hypr/windowrules.conf").read_text()
        blocks = re.findall(r"windowrule\s*\{([^}]*)\}", rules_text, re.S)
        parsed = []
        for blk in blocks:
            props: dict[str, str] = {}
            for ln in blk.splitlines():
                ln = ln.split("#", 1)[0].strip()
                if "=" in ln:
                    k, _, v = ln.partition("=")
                    props[k.strip()] = v.strip()
            parsed.append(props)

        def matches_float_center(app_class: str) -> bool:
            floats = False
            centers = False
            for p in parsed:
                pat = p.get("match:class")
                if not pat:
                    continue
                if re.search(pat, app_class):
                    if p.get("float") in ("yes", "on", "true", "1"):
                        floats = True
                    if p.get("center") in ("yes", "on", "true", "1"):
                        centers = True
            return floats and centers

        for cls in (
            "obuntu-float",
            "dev.obuntu.float",
            "obuntu-ai",
            "dev.obuntu.ai",
            "obuntu-enterprise",
            "dev.obuntu.enterprise",
            "dev.obuntu.spacedock",
            "dev.obuntu.form",
            "dev.obuntu.settings",
            "dev.obuntu.picker",
            "org.quickshell",
            "zenity",
            "yad",
            "xdg-desktop-portal-gtk",
            "xdg-desktop-portal-hyprland",
            "hyprland-share-picker",
            "hyprpolkitagent",
            "gcr-prompter",
            "org.pulseaudio.pavucontrol",
        ):
            self.assertTrue(matches_float_center(cls), f"{cls} must float and center in windowrules.conf")

    def test_gui_menu_and_agent_api_expose_all_four_layouts(self):
        menu = json.loads((SHARE / "menu/obuntu-menu.json").read_text())
        self.assertIn("look.windows", menu["menus"])
        self.assertIn("look.windows.layout", menu["menus"])
        layout_item = next(it for it in menu["menus"]["look.windows"]["items"] if it.get("id") == "window_layout_mode")
        self.assertEqual(layout_item.get("state"), "obuntu-window layout status")
        choice_cmds = {ch.get("cmd") for ch in layout_item.get("choices", [])}
        for m in wl.LAYOUTS:
            self.assertIn(f"obuntu-window layout {m}", choice_cmds)
        snap_acts = {it.get("action") for it in menu["menus"]["look.windows.layout"]["items"]}
        self.assertIn("obuntu-toggle layout", snap_acts)
        self.assertIn("obuntu-window snap left", snap_acts)

        desk = (SHARE / "quickshell/overlays/DesktopMenu.qml").read_text()
        qp = (SHARE / "quickshell/panels/QuickPanel.qml").read_text()
        for src in (desk, qp):
            for label in ("Freedom", "Stacked", "Tiling", "Master"):
                self.assertIn(label, src)
            self.assertIn("obuntu-window", src)

        # Agent API capability
        self.assertIn("windows.layout", agent_api.REGISTRY)
        self.assertEqual(agent_api.resolve_id("window_layout"), "windows.layout")
        self.assertEqual(agent_api.match_intent("switch to freedom layout"), ("windows.layout", "freedom"))
        self.assertEqual(agent_api.match_intent("use stacked window layout"), ("windows.layout", "stacked"))


if __name__ == "__main__":
    unittest.main()
