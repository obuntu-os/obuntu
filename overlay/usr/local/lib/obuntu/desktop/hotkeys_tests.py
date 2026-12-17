"""Tests for the keyboard shortcuts backend (hotkeys.py / obuntu-hotkeys).

    python3 /usr/local/lib/obuntu/desktop/hotkeys_tests.py

Each test uses a temp HOME with its own hyprland.conf and a fake `hyprctl` that serves
`binds -j` from the config files (so a "reload" really changes the live list), reports
`configerrors` when obuntu-keys.conf contains BADKEY, and logs dispatches. Nothing here
talks to a real Hyprland.
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import os
import shutil
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

LIB = Path(__file__).resolve().parents[1]  # .../lib/obuntu
sys.path.insert(0, str(LIB))
from desktop import hotkeys as hk  # noqa: E402

FAKE_HYPRCTL = """#!/usr/bin/env python3
import json, os, sys
sys.path.insert(0, {lib!r})
from desktop import hotkeys as hk
log = os.environ["FAKE_HYPR_LOG"]
args = sys.argv[1:]
with open(log, "a") as fh:
    fh.write(" ".join(args) + "\\n")
if args[:1] == ["binds"]:
    cfg = hk.scan_config()
    out = []
    for b in cfg["binds"]:
        if not b["active"]:
            continue
        out.append({{"locked": "l" in b["flags"], "mouse": "m" in b["flags"], "release": "r" in b["flags"],
                    "repeat": "e" in b["flags"], "longPress": False, "non_consuming": "n" in b["flags"],
                    "has_description": "d" in b["flags"], "modmask": b["mods"], "submap": b["submap"],
                    "key": b["key"], "keycode": 0, "catch_all": False,
                    "description": b["desc"] if "d" in b["flags"] else "",
                    "dispatcher": b["dispatcher"], "arg": b["arg"]}})
    print(json.dumps(out))
elif args[:1] == ["configerrors"]:
    p = hk.keys_conf()
    bad = p.exists() and "BADKEY" in p.read_text()
    print(json.dumps(["Config error in obuntu-keys.conf: invalid key BADKEY"] if bad else [""]))
elif args[:1] == ["layers"]:
    f = os.environ.get("FAKE_HYPR_LAYERS")
    print(open(f).read() if f and os.path.exists(f) else "{{}}")
elif args[:1] in (["reload"], ["dispatch"]):
    print("ok")
else:
    sys.exit(1)
"""

SYSTEM_BINDINGS = """\
$mod = SUPER
bind = $mod, Space, exec, obuntu-menu # @desc: Core | Open unified command menu
bind = $mod, K, exec, obuntu-hotkeys # @desc: Core | Keyboard shortcuts
bind = $mod, W, killactive, # @desc: Windows | Close active window
bind = $mod, Q, killactive, # @desc: Windows | Close active window (alt)
bind = $mod, 1, workspace, 1 # @desc: Workspaces | Switch to workspace 1
bind = $mod ALT, P, exec, obuntu-computer pilot panel # @desc: AI | Pilot panel
bind = , Print, exec, obuntu-capture region # @desc: Capture | Screenshot region (save + copy)
bind = $mod SHIFT, S, exec, obuntu-capture region # @desc: Capture | Screenshot region (Windows-style)
bind = ALT, Space, exec, obuntu-dictate key-down # @desc: Obuntu Voice | Speak
bindr = ALT, Space, exec, obuntu-dictate key-up
bindl = , XF86AudioMute, exec, wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle
bind = $mod CTRL, X, exec, obuntu-ai panel # @desc: AI | AI Hub
bind = $mod, Tab, workspace, e+1 ## not a comment # @desc: Workspaces | Next workspace
bindm = $mod, mouse:272, movewindow
bindd = $mod, F1, Show help, exec, obuntu-help

submap = obuntu-keycapture
bind = , Escape, submap, reset
submap = reset
"""


class Env:
    """A temp HOME + system dir + fake hyprctl."""

    def __init__(self, user_conf: str = "", extra_files: dict | None = None, keys_sourced: bool = True):
        self.root = Path(tempfile.mkdtemp(prefix="obk-test-"))
        self.home = self.root / "home"
        self.sys = self.root / "sys"
        (self.home / ".config/hypr").mkdir(parents=True)
        self.sys.mkdir()
        (self.sys / "bindings.conf").write_text(SYSTEM_BINDINGS)
        hc = [f"source = {self.sys}/bindings.conf"]
        if keys_sourced:
            hc.append("source = ~/.config/hypr/obuntu-keys.conf")
        hc.append("# User overrides (preserved across upgrades)")
        hc.append("source = ~/.config/hypr/user.conf")
        for name in (extra_files or {}):
            hc.append(f"source = ~/.config/hypr/{name}")
        (self.home / ".config/hypr/hyprland.conf").write_text("\n".join(hc) + "\n")
        (self.home / ".config/hypr/user.conf").write_text(user_conf)
        (self.home / ".config/hypr/obuntu-keys.conf").write_text("# empty\n")
        for name, text in (extra_files or {}).items():
            (self.home / ".config/hypr" / name).write_text(text)
        self.fake = self.root / "hyprctl"
        self.fake.write_text(FAKE_HYPRCTL.format(lib=str(LIB)))
        self.fake.chmod(0o755)
        self.log = self.root / "hyprctl.log"
        self.saved = {}
        env = {"HOME": str(self.home), "XDG_CONFIG_HOME": "", "OBUNTU_HYPRCTL": str(self.fake),
               "FAKE_HYPR_LOG": str(self.log), "OBUNTU_HOTKEYS_SETTLE": "0",
               "XDG_RUNTIME_DIR": str(self.root / "run"), "OBUNTU_HYPR_CONF": "",
               "OBUNTU_HYPR_SYSTEM_DIR": str(self.sys)}
        for k, v in env.items():
            self.saved[k] = os.environ.get(k)
            if v == "":
                os.environ.pop(k, None)
            else:
                os.environ[k] = v
        self.old_sys = hk.SYSTEM_DIR
        hk.SYSTEM_DIR = str(self.sys)

    def close(self):
        hk.SYSTEM_DIR = self.old_sys
        for k, v in self.saved.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v
        shutil.rmtree(self.root, ignore_errors=True)

    def calls(self) -> list[str]:
        return self.log.read_text().splitlines() if self.log.exists() else []

    def keys_text(self) -> str:
        return (self.home / ".config/hypr/obuntu-keys.conf").read_text()


def row(data, desc=None, combo=None, release=False):
    for r in data["rows"]:
        if desc is not None and r["desc"] != desc:
            continue
        if combo is not None and r["combo"] != combo:
            continue
        if r["release"] != release:
            continue
        return r
    raise AssertionError(f"no row {desc!r} {combo!r}")


class Base(unittest.TestCase):
    user_conf = ""
    extra: dict = {}

    def setUp(self):
        self.env = Env(self.user_conf, self.extra)

    def tearDown(self):
        self.env.close()


class ParseTests(Base):
    user_conf = "bind = SUPER ALT, U, exec, foo # @desc: Apps | My foo\n"

    def test_mods(self):
        self.assertEqual(hk.parse_mods("$mod SHIFT", {"mod": "SUPER"}), 64 | 1)
        self.assertEqual(hk.parse_mods("SUPER_CTRL"), 64 | 4)
        self.assertEqual(hk.parse_mods("control+alt"), 4 | 8)
        self.assertEqual(hk.parse_mods(""), 0)
        self.assertEqual(hk.mods_str(64 | 8 | 1), "SUPER ALT SHIFT")
        self.assertEqual(hk.parse_combo("SUPER ALT, K"), (72, "K"))
        self.assertEqual(hk.parse_combo("SUPER+ALT+K"), (72, "K"))

    def test_keycaps(self):
        self.assertEqual(hk.keycaps(65, "Print"), ["Super", "⇧ Shift", "Print"])
        self.assertEqual(hk.key_label("COMMA"), ",")
        self.assertEqual(hk.key_label("return"), "Enter")
        self.assertEqual(hk.key_label("k"), "K")

    def test_scan(self):
        cfg = hk.scan_config()
        b = [x for x in cfg["binds"] if x["key"] == "Space" and x["mods"] == 64][0]
        self.assertEqual((b["category"], b["desc"], b["dispatcher"], b["arg"]), ("Core", "Open unified command menu", "exec", "obuntu-menu"))
        tab = [x for x in cfg["binds"] if x["key"] == "Tab"][0]
        self.assertEqual(tab["arg"], "e+1 # not a comment")        # '##' is a literal '#'
        self.assertEqual(tab["desc"], "Next workspace")
        f1 = [x for x in cfg["binds"] if x["key"] == "F1"][0]
        self.assertEqual((f1["desc"], f1["dispatcher"], f1["arg"]), ("Show help", "exec", "obuntu-help"))
        cap = [x for x in cfg["binds"] if x["submap"] == "obuntu-keycapture"]
        self.assertEqual(len(cap), 1)
        user = [x for x in cfg["binds"] if x["key"] == "U"][0]
        self.assertTrue(user["file"].endswith("user.conf"))

    def test_unbind_deactivates_earlier(self):
        (self.env.home / ".config/hypr/user.conf").write_text("unbind = SUPER, W\n")
        cfg = hk.scan_config()
        w = [x for x in cfg["binds"] if x["key"] == "W"][0]
        self.assertFalse(w["active"])

    def test_source_glob(self):
        d = self.env.home / ".config/hypr/more"
        d.mkdir()
        (d / "a.conf").write_text("bind = SUPER, F9, exec, a\n")
        (d / "b.conf").write_text("bind = SUPER, F10, exec, b\n")
        with open(self.env.home / ".config/hypr/user.conf", "a") as fh:
            fh.write("source = ~/.config/hypr/more/*.conf\n")
        keys = {x["key"] for x in hk.scan_config()["binds"]}
        self.assertTrue({"F9", "F10"} <= keys)


class ListTests(Base):
    user_conf = "bind = SUPER, Q, exec, my-thing # @desc: Apps | Mine\n"
    extra = {"openwhispr-binds.conf": "bind = CTRL, Super_L, exec, dbus-send --session --dest=com.openwhispr.App /com/openwhispr/App com.openwhispr.App.Toggle\n"}

    def test_merge_and_words(self):
        d = hk.build_list()
        self.assertTrue(d["live"])
        r = row(d, combo="Super + Space")
        self.assertEqual((r["desc"], r["category"], r["source"]), ("Open unified command menu", "System", "Obuntu default"))
        self.assertTrue(r["editable"])
        mute = row(d, combo="Mute")
        self.assertEqual(mute["desc"], "Mute / unmute sound")
        self.assertFalse(mute["described"])
        ow = row(d, combo="Ctrl + Super")
        self.assertEqual((ow["desc"], ow["category"], ow["source"]), ("OpenWhispr: start / stop dictation", "Voice", "OpenWhispr"))
        self.assertFalse(ow["editable"])                         # read after obuntu-keys.conf
        self.assertEqual(row(d, combo="Super + 1")["category"], "Workspaces")
        self.assertEqual(row(d, combo="Super + Alt + P")["category"], "AI & Computer use")
        self.assertFalse(row(d, combo="Alt + Space", release=True)["editable"])
        self.assertIn("Super + Left drag", [x["combo"] for x in d["rows"]])

    def test_conflicts(self):
        d = hk.build_list()
        clashes = [c["combo"] for c in d["conflicts"]]
        self.assertEqual(clashes, ["Super + Q"])                 # default + user.conf both fire
        self.assertNotIn("Alt + Space", clashes)                  # press + release is not a clash
        self.assertTrue(row(d, desc="Mine")["conflict"])
        self.assertEqual(hk.main(["conflicts", "--json"]), 1)

    def test_plain_cli(self):
        self.assertIn("Open unified command menu", hk.plain(hk.build_list()))

    def test_offline_fallback(self):
        os.environ["OBUNTU_HYPRCTL"] = "/nonexistent/hyprctl"
        d = hk.build_list()
        self.assertFalse(d["live"])
        self.assertEqual(row(d, combo="Super + K")["desc"], "Keyboard shortcuts")


class ChangeTests(Base):
    user_conf = "bind = SUPER, U, exec, user-thing # @desc: Apps | User thing\n"

    def test_set_moves_and_orders_unbind_first(self):
        d = hk.build_list()
        k = row(d, combo="Super + K")
        res = hk.op_set(k["id"], "SUPER ALT, K")
        self.assertTrue(res["ok"] and res["reloaded"])
        text = self.env.keys_text()
        lines = [l for l in text.splitlines() if l and not l.startswith("#")]
        self.assertEqual(lines[0], "unbind = SUPER, K")
        self.assertIn("bind = SUPER ALT, K, exec, obuntu-hotkeys # @desc: Core | Keyboard shortcuts", lines)
        self.assertLess(lines.index("unbind = SUPER, K"), lines.index("bind = SUPER ALT, K, exec, obuntu-hotkeys # @desc: Core | Keyboard shortcuts"))
        self.assertIn("reload", self.env.calls())
        d2 = hk.build_list()
        moved = row(d2, desc="Keyboard shortcuts")
        self.assertEqual(moved["combo"], "Super + Alt + K")
        self.assertTrue(moved["changed"])
        self.assertNotIn("Super + K", [x["combo"] for x in d2["rows"]])
        # back to its own keys drops the override
        hk.op_set(moved["id"], "SUPER, K")
        self.assertEqual(hk.load_state()["overrides"], [])

    def test_kept_binds_on_same_combo(self):
        # Super+Q and Super+W both close: moving W must not touch Q; moving Q keeps W
        d = hk.build_list()
        hk.op_set(row(d, combo="Super + W")["id"], "SUPER CTRL, W")
        d2 = hk.build_list()
        self.assertEqual(row(d2, desc="Close active window")["combo"], "Super + Ctrl + W")
        self.assertEqual(row(d2, desc="Close active window (alt)")["combo"], "Super + Q")

    def test_same_action_two_keys(self):
        # Print and Super+Shift+S both take a region screenshot: move only the one picked
        d = hk.build_list()
        hk.op_set(row(d, combo="Super + ⇧ Shift + S")["id"], "SUPER CTRL, S")
        combos = sorted(r["combo"] for r in hk.build_list()["rows"] if r["arg"] == "obuntu-capture region")
        self.assertEqual(combos, ["Print", "Super + Ctrl + S"])

    def test_release_partner_moves_too(self):
        d = hk.build_list()
        hk.op_set(row(d, combo="Alt + Space")["id"], "SUPER, V")
        d2 = hk.build_list()
        self.assertEqual(row(d2, desc="Speak")["combo"], "Super + V")
        self.assertEqual(row(d2, combo="Super + V", release=True)["arg"], "obuntu-dictate key-up")
        self.assertNotIn("Alt + Space", [x["combo"] for x in d2["rows"]])

    def test_conflict_needs_choice(self):
        d = hk.build_list()
        k = row(d, combo="Super + K")
        with self.assertRaises(hk.UserError) as cm:
            hk.op_set(k["id"], "SUPER, Space")
        self.assertEqual(cm.exception.code, 3)
        self.assertEqual(cm.exception.extra["conflicts"][0]["desc"], "Open unified command menu")
        self.assertEqual(hk.main(["set", k["id"], "--to", "SUPER, Space", "--json"]), 3)

    def test_swap(self):
        d = hk.build_list()
        hk.op_set(row(d, combo="Super + K")["id"], "SUPER, Space", "swap")
        d2 = hk.build_list()
        self.assertEqual(row(d2, desc="Keyboard shortcuts")["combo"], "Super + Space")
        self.assertEqual(row(d2, desc="Open unified command menu")["combo"], "Super + K")
        self.assertEqual(d2["conflicts"], [])

    def test_replace(self):
        d = hk.build_list()
        hk.op_set(row(d, combo="Super + K")["id"], "SUPER, Space", "replace")
        d2 = hk.build_list()
        self.assertEqual(row(d2, desc="Keyboard shortcuts")["combo"], "Super + Space")
        self.assertNotIn("Open unified command menu", [x["desc"] for x in d2["rows"]])
        self.assertEqual([x["desc"] for x in hk.disabled_list()], ["Open unified command menu"])

    def test_blocked_by_user_conf(self):
        d = hk.build_list()
        with self.assertRaises(hk.UserError) as cm:
            hk.op_set(row(d, combo="Super + K")["id"], "SUPER, U", "replace")
        self.assertEqual(cm.exception.code, 4)
        self.assertFalse(row(d, desc="User thing")["editable"])

    def test_disable_and_reset(self):
        d = hk.build_list()
        hk.op_disable(row(d, combo="Super + 1")["id"])
        self.assertIn("unbind = SUPER, 1", self.env.keys_text())
        self.assertNotIn("Super + 1", [x["combo"] for x in hk.build_list()["rows"]])
        ident = hk.disabled_list()[0]["ident"]
        self.assertEqual(hk.main(["enable", ident]), 0)
        self.assertIn("Super + 1", [x["combo"] for x in hk.build_list()["rows"]])
        hk.op_set(row(hk.build_list(), combo="Super + K")["id"], "SUPER ALT, K")
        hk.op_reset(row(hk.build_list(), desc="Keyboard shortcuts")["id"])
        self.assertEqual(row(hk.build_list(), desc="Keyboard shortcuts")["combo"], "Super + K")
        with self.assertRaises(hk.UserError):
            hk.op_reset(row(hk.build_list(), desc="Keyboard shortcuts")["id"])
        hk.op_disable(row(hk.build_list(), combo="Super + 1")["id"])
        hk.op_reset(everything=True)
        self.assertEqual(hk.load_state(), {"version": 1, "overrides": [], "added": []})
        self.assertNotIn("unbind", self.env.keys_text())

    def test_add(self):
        res = hk.op_add("SUPER ALT, J", "exec", "obuntu-ai threads open", "Obuntu AI threads", "AI & Computer use")
        self.assertTrue(res["ok"])
        r = row(hk.build_list(), combo="Super + Alt + J")
        self.assertEqual((r["desc"], r["category"], r["source"]), ("Obuntu AI threads", "AI & Computer use", "Changed by you"))
        self.assertTrue(r["editable"])
        hk.op_set(r["id"], "SUPER ALT, H")
        self.assertEqual(row(hk.build_list(), desc="Obuntu AI threads")["combo"], "Super + Alt + H")
        hk.op_disable(row(hk.build_list(), desc="Obuntu AI threads")["id"])
        self.assertEqual(hk.load_state()["added"], [])
        with self.assertRaises(hk.UserError):
            hk.op_add("SUPER, K", "exec", "x", "x")              # in use, no --replace
        with self.assertRaises(hk.UserError):
            hk.op_add("K", "exec", "x", "x")                     # no modifier: would break typing

    def test_validate(self):
        for bad in ("SHIFT, A", ", a", "SUPER, ", "SUPER, Super_L", "SUPER, a;b"):
            with self.assertRaises((hk.UserError, ValueError), msg=bad):
                m, k = hk.parse_combo(bad)
                hk.validate_combo(m, k)
        for good in (", Print", ", F5", ", XF86Launch1", "SUPER, code:10", "CTRL ALT, Delete"):
            m, k = hk.parse_combo(good)
            hk.validate_combo(m, k)

    def test_rollback_on_config_error(self):
        d = hk.build_list()
        hk.op_set(row(d, combo="Super + K")["id"], "SUPER ALT, K")
        good_conf, good_state = self.env.keys_text(), hk.state_file().read_text()
        res = hk.op_set(row(hk.build_list(), combo="Super + W")["id"], "SUPER, BADKEY")
        self.assertFalse(res["ok"])
        self.assertTrue(res["rolled_back"])
        self.assertIn("BADKEY", res["errors"][0])
        self.assertEqual(self.env.keys_text(), good_conf)
        self.assertEqual(hk.state_file().read_text(), good_state)
        self.assertEqual(self.env.calls().count("reload"), 3)    # good, bad, rollback
        self.assertEqual(hk.main(["set", row(hk.build_list(), combo="Super + W")["id"], "--to", "SUPER, BADKEY"]), 5)

    def test_preexisting_error_is_not_ours(self):
        # an error that was already there before the change doesn't roll it back
        p = hk.keys_conf()
        before = hk.config_errors
        hk.config_errors = lambda: ["error in monitors.conf"]
        try:
            res = hk.op_set(row(hk.build_list(), combo="Super + K")["id"], "SUPER ALT, K")
        finally:
            hk.config_errors = before
        self.assertTrue(res["ok"])
        self.assertIn("SUPER ALT, K", p.read_text())


class SourceLineTests(unittest.TestCase):
    def test_insert_before_user_conf_and_idempotent(self):
        d = Path(tempfile.mkdtemp(prefix="obk-src-"))
        try:
            c = d / "hyprland.conf"
            c.write_text("source = /usr/share/obuntu/hypr/bindings.conf\nsource = /usr/share/obuntu/hypr/input.conf\n\n"
                         "# User overrides (preserved across upgrades)\n\nsource = ~/.config/hypr/user.conf\n"
                         "source = /x/openwhispr-binds.conf\n")
            self.assertTrue(hk.ensure_source_line(c))
            lines = c.read_text().splitlines()
            i = lines.index(hk.SOURCE_LINE)
            self.assertLess(lines.index("source = /usr/share/obuntu/hypr/bindings.conf"), i)
            self.assertLess(i, lines.index("# User overrides (preserved across upgrades)"))
            self.assertFalse(hk.ensure_source_line(c))
            self.assertEqual(c.read_text().count("obuntu-keys.conf"), 1)
            c.write_text("source = a.conf\n")
            self.assertTrue(hk.ensure_source_line(c))
            self.assertTrue(c.read_text().rstrip().endswith(hk.SOURCE_LINE))
        finally:
            shutil.rmtree(d, ignore_errors=True)

    def test_unsourced_then_prepared(self):
        env = Env(keys_sourced=False)
        try:
            d = hk.build_list()
            self.assertFalse(d["keys_conf_sourced"])
            hk.op_set(row(d, combo="Super + K")["id"], "SUPER ALT, K")
            self.assertIn("obuntu-keys.conf", (env.home / ".config/hypr/hyprland.conf").read_text())
            self.assertEqual(row(hk.build_list(), desc="Keyboard shortcuts")["combo"], "Super + Alt + K")
        finally:
            env.close()


class CaptureGuardTests(Base):
    def test_timeout_resets(self):
        layers = self.env.root / "layers.json"
        layers.write_text(json.dumps({"eDP-1": {"levels": {"3": [{"namespace": hk.LAYER_NAMESPACE}]}}}))
        os.environ["FAKE_HYPR_LAYERS"] = str(layers)
        try:
            self.assertEqual(hk.capture_guard(timeout=0.5, poll=0.05), 0)
        finally:
            os.environ.pop("FAKE_HYPR_LAYERS", None)
        calls = [c for c in self.env.calls() if c.startswith("dispatch")]
        self.assertEqual(calls, ["dispatch submap obuntu-keycapture", "dispatch submap reset"])
        self.assertFalse(hk.capture_token().exists())

    def test_panel_gone_resets(self):
        os.environ["FAKE_HYPR_LAYERS"] = str(self.env.root / "none.json")   # {}: no panel surface
        try:
            import time
            t = time.monotonic()
            hk.capture_guard(timeout=5, poll=0.05, grace=0.3)
            self.assertLess(time.monotonic() - t, 2)
        finally:
            os.environ.pop("FAKE_HYPR_LAYERS", None)
        self.assertEqual(self.env.calls()[-1], "dispatch submap reset")

    def test_panel_still_opening_is_not_gone(self):
        # The panel's layer maps a moment after the capture starts: the guard must not reset early
        import time
        os.environ["FAKE_HYPR_LAYERS"] = str(self.env.root / "none.json")
        try:
            t = time.monotonic()
            hk.capture_guard(timeout=0.6, poll=0.05, grace=5)
            self.assertGreaterEqual(time.monotonic() - t, 0.5)
        finally:
            os.environ.pop("FAKE_HYPR_LAYERS", None)

    def test_end_token_resets(self):
        import threading
        layers = self.env.root / "layers.json"
        layers.write_text(json.dumps([{"namespace": hk.LAYER_NAMESPACE}]))
        os.environ["FAKE_HYPR_LAYERS"] = str(layers)
        try:
            th = threading.Thread(target=hk.capture_guard, kwargs={"timeout": 5, "poll": 0.05})
            th.start()
            import time
            for _ in range(100):
                if hk.capture_token().exists():
                    break
                time.sleep(0.02)
            hk.capture_end()
            th.join(3)
            self.assertFalse(th.is_alive())
        finally:
            os.environ.pop("FAKE_HYPR_LAYERS", None)
        self.assertEqual(self.env.calls()[-1], "dispatch submap reset")


class ActionsTests(Base):
    def test_actions(self):
        menu = self.env.root / "menu.json"
        menu.write_text(json.dumps({"menus": {"learn": {"title": "Learn...", "items": [
            {"id": "lrn_keys", "label": "Keyboard shortcuts", "action": "obuntu-hotkeys open"},
            {"id": "sub", "label": "Sub", "submenu": "x"}]}}}))
        os.environ["OBUNTU_MENU_JSON"] = str(menu)
        try:
            acts = hk.actions()
        finally:
            os.environ.pop("OBUNTU_MENU_JSON", None)
        labels = [a["label"] for a in acts]
        self.assertIn("Computer use: Pilot panel", labels)
        self.assertIn("Keyboard shortcuts", [a["label"] for a in acts if a["group"] == "Menu: Learn"])
        self.assertNotIn("Sub", labels)


if __name__ == "__main__":
    unittest.main(verbosity=1)
