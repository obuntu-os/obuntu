#!/usr/bin/env python3
"""Offline tests for the Obuntu Agent API (system.agent_api).

Run:  cd /usr/local/lib/obuntu && HOME=$(mktemp -d) python3 -m unittest system.agent_api_tests
Every command goes to a fake runner that simulates the desktop; nothing on this machine is read
from or changed (no wpctl, nmcli, hyprctl or obuntu-* CLI is ever started).
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import json
import os
import pathlib
import re
import shutil
import sys
import tempfile
import time
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from system import agent_api as A  # noqa: E402


class FakeDesktop:
    """Simulated desktop state behind a fake command runner. Records every command."""

    def __init__(self, root: pathlib.Path, *, lag: int = 0, ignore_sets: bool = False):
        self.root = root
        self.calls: list[list[str]] = []
        self.spawned: list[list[str]] = []
        self.lag = lag                  # reads that still show the old value after a change
        self.ignore_sets = ignore_sets  # the CLI "succeeds" but nothing changes
        self.pending: list[tuple[int, str, object]] = []
        self.s = {"volume": 30, "mute": False, "mic": False, "dnd": False, "wifi": True, "brightness": 50,
                  "kbd": 1, "night": False, "profile": "balanced", "ws": 2}
        self.hide = set()               # commands that are "not installed"
        self.slow: dict[str, float] = {}

    # --- runner ------------------------------------------------------------------
    def run(self, argv: list[str], timeout: float) -> A.Result:
        self.calls.append(list(argv))
        if argv[0] in self.hide:
            raise A.Unavailable(f"{argv[0]} is not installed")
        if argv[0] in self.slow:
            if self.slow[argv[0]] > timeout:
                time.sleep(timeout)
                raise A.Unavailable(f"{argv[0]} timed out")
            time.sleep(self.slow[argv[0]])
        self._tick()
        return self._answer(argv)

    def spawn(self, argv: list[str]) -> None:
        self.spawned.append(list(argv))

    def _tick(self) -> None:
        keep = []
        for n, k, v in self.pending:
            if n <= 0:
                self.s[k] = v
            else:
                keep.append((n - 1, k, v))
        self.pending = keep

    def _change(self, key: str, value: object) -> A.Result:
        if not self.ignore_sets:
            if self.lag:
                self.pending.append((self.lag, key, value))
            else:
                self.s[key] = value
        return A.Result(0, "")

    def _answer(self, a: list[str]) -> A.Result:
        s = self.s
        if a[:2] == ["wpctl", "get-volume"]:
            src = a[2] == A.SOURCE
            vol = 1.0 if src else s["volume"] / 100
            muted = s["mic"] if src else s["mute"]
            return A.Result(0, f"Volume: {vol:.2f}" + (" [MUTED]" if muted else "") + "\n")
        if a[:2] == ["wpctl", "set-volume"]:
            return self._change("volume", int(round(float(a[-1]) * 100)))
        if a[:2] == ["wpctl", "set-mute"]:
            return self._change("mic" if a[2] == A.SOURCE else "mute", a[3] == "1")
        if a[:2] == ["brightnessctl", "-m"]:
            if "backlight" in a:
                return A.Result(0, f"intel_backlight,backlight,{s['brightness'] * 240},{s['brightness']}%,24000\n")
            return A.Result(0, f"dell::kbd_backlight,leds,{s['kbd']},{s['kbd'] * 50}%,2\n")
        if a[:2] == ["brightnessctl", "-q"]:
            if "backlight" in a:
                return self._change("brightness", int(a[-1].rstrip("%")))
            return self._change("kbd", int(a[-1]))
        if a[0] == "makoctl":
            return A.Result(0, "default\n" + ("do-not-disturb\n" if s["dnd"] else ""))
        if a[:2] == ["obuntu-notify-ctl", "dnd"]:
            return self._change("dnd", a[2] == "on")
        if a[:3] == ["nmcli", "-t", "-f"] and a[3] == "WIFI-HW,WIFI,WWAN-HW,WWAN":
            return A.Result(0, f"enabled:{'enabled' if s['wifi'] else 'disabled'}:missing:enabled\n")
        if a[:3] == ["obuntu-network", "radio", "wifi"]:
            return self._change("wifi", a[3] == "on")
        if a[:3] == ["nmcli", "-t", "-f"] and a[3] == "CONNECTIVITY":
            return A.Result(0, "full\n")
        if a[:3] == ["nmcli", "-t", "-f"] and a[3] == "TYPE,NAME" and "--active" in a:
            return A.Result(0, "802-11-wireless:Smith Family WiFi\nvpn:Work\\:VPN\nloopback:lo\n")
        if a[:3] == ["nmcli", "-t", "-f"] and a[3] == "TYPE,NAME":
            return A.Result(0, "802-11-wireless:Smith Family WiFi\nvpn:Work\\:VPN\nwireguard:Home WG\n")
        if a[0] == "pgrep":
            return A.Result(0 if s["night"] else 1, "")
        if a[:2] == ["obuntu-toggle", "nightlight"]:
            return self._change("night", not s["night"])
        if a[0] == "busctl":
            return A.Result(0, f's "{s["profile"]}"\n')
        if a[:2] == ["obuntu-power", "set"]:
            return self._change("profile", a[2])
        if a[:3] == ["hyprctl", "-j", "clients"]:
            return A.Result(0, json.dumps([
                {"address": "0x1", "class": "firefox", "title": "Inbox - jane@example.com", "mapped": True,
                 "workspace": {"id": 2, "name": "2"}, "focusHistoryID": 0},
                {"address": "0x2", "class": "com.mitchellh.ghostty", "title": "jane@host: ~", "mapped": True,
                 "workspace": {"id": 1, "name": "1"}, "focusHistoryID": 1}]))
        if a[:3] == ["hyprctl", "-j", "activewindow"]:
            return A.Result(0, json.dumps({"address": "0x1", "class": "firefox", "title": "Inbox - jane@example.com",
                                           "workspace": {"id": 2, "name": "2"}, "focusHistoryID": 0}))
        if a[:3] == ["hyprctl", "-j", "activeworkspace"]:
            return A.Result(0, json.dumps({"id": s["ws"], "name": str(s["ws"])}))
        if a[:3] == ["hyprctl", "-j", "monitors"]:
            return A.Result(0, json.dumps([{"name": "eDP-1", "make": "Jane's", "model": "Laptop Panel", "width": 2560,
                                            "height": 1600, "refreshRate": 60.0, "scale": 1.6, "focused": True}]))
        if a[:3] == ["hyprctl", "dispatch", "workspace"]:
            return self._change("ws", int(a[3]))
        if a[0].startswith("obuntu-"):
            return A.Result(0, "")
        return A.Result(127, "", f"unexpected command {a}")

    def ctx(self, **kw) -> A.Ctx:
        env = {"HOME": str(self.root), "XDG_CONFIG_HOME": str(self.root / "config"),
               "XDG_STATE_HOME": str(self.root / "state"), "XDG_RUNTIME_DIR": str(self.root / "run"),
               "HYPRLAND_INSTANCE_SIGNATURE": "test", "PATH": "/nonexistent",
               "XDG_CONFIG_DIRS": str(self.root / "etc-xdg"), "XDG_DATA_DIRS": str(self.root / "share"),
               "XDG_DATA_HOME": str(self.root / "local-share")}
        clock = {"t": 0.0}

        def sleep(s: float) -> None:
            clock["t"] += s

        kw.setdefault("sleep", sleep)
        kw.setdefault("clock", lambda: clock["t"])
        return A.Ctx(runner=self.run, spawn=self.spawn, env=env, sys_root=str(self.root / "sys"),
                     tmp_dir=str(self.root / "tmp"), themes_dir=self.root / "themes", **kw)

    def sets(self) -> list[list[str]]:
        reads = ("get-volume", "-m", "get-property")
        return [c for c in self.calls if not (c[0] in ("makoctl", "pgrep", "hyprctl") and c[1] != "dispatch")
                and not any(r in c for r in reads) and c[:2] != ["nmcli", "-t"]]


class Base(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="agent-api-tests-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.fake = FakeDesktop(self.tmp)


class RegistryTests(Base):
    def test_every_capability_is_well_formed(self):
        self.assertGreaterEqual(len(A.REGISTRY), 30)
        for cid, cap in A.REGISTRY.items():
            with self.subTest(cid):
                self.assertEqual(cid, cap.id)
                self.assertRegex(cid, r"^[a-z]+\.[a-z_]+$")
                self.assertTrue(cap.description.strip())
                self.assertIn("type", cap.schema)
                self.assertTrue(callable(cap.get))          # every set has a get (verify needs it)
                self.assertIn(cap.safety, (A.SAFE, A.CONFIRM))
                if cap.settable:
                    self.assertTrue(callable(cap.set))
                    json.dumps(cap.describe())
                d = cap.describe()
                self.assertEqual(d["settable"], cap.settable)

    def test_required_capabilities_exist(self):
        for cid in ("appearance.theme", "appearance.mode", "audio.volume", "audio.mute", "display.brightness",
                    "keyboard.backlight", "notifications.dnd", "dock.autohide", "dock.size", "bar.visible",
                    "windows.list", "workspace.active", "apps.default_browser", "network.wifi", "network.vpn",
                    "power.profile", "display.night_light", "appearance.wallpaper", "apps.installed", "apps.running"):
            self.assertIn(cid, A.REGISTRY)
        self.assertEqual(A.resolve_id("night_light"), "display.night_light")
        self.assertEqual(A.resolve_id("wallpaper"), "appearance.wallpaper")
        for alias, target in A.ALIASES.items():
            self.assertIn(target, A.REGISTRY, alias)

    def test_risky_settings_are_confirm_class(self):
        self.assertEqual(A.REGISTRY["network.vpn"].safety, A.CONFIRM)
        self.assertEqual(A.REGISTRY["display.scale"].safety, A.CONFIRM)
        self.assertEqual(A.safety_of("network.wifi", "off")[0], A.CONFIRM)
        self.assertEqual(A.safety_of("network.wifi", "on")[0], A.SAFE)
        self.assertEqual(A.safety_of("input.touchpad", False)[0], A.CONFIRM)
        self.assertEqual(A.safety_of("audio.volume", "40")[0], A.SAFE)
        self.assertEqual(A.safety_of("no.such", "1")[0], A.CONFIRM)
        self.assertEqual(A.safety_of("windows.list", "1")[0], A.CONFIRM)  # read-only: never silently "safe"

    def test_catalog_lists_every_settable_capability(self):
        cat = A.catalog_text()
        for cid, cap in A.REGISTRY.items():
            if cap.settable:
                self.assertIn(cid.rpartition(".")[2], cat, cid)
            else:
                self.assertNotIn(cid + "=", cat)
        self.assertLess(len(cat), 1200)

    def test_read_only_and_unknown(self):
        ctx = self.fake.ctx()
        self.assertIn("read-only", A.apply("windows.list", "x", ctx=ctx)["error"])
        self.assertIn("unknown", A.apply("nope.nope", "x", ctx=ctx)["error"])
        snap = A.snapshot(["nope.nope"], ctx=ctx)["capabilities"]["nope.nope"]
        self.assertFalse(snap["available"])


class ReadTests(Base):
    def test_snapshot_reads_and_shares_hyprctl(self):
        snap = A.snapshot(["audio.volume", "audio.mute", "windows.list", "apps.running", "windows.focused",
                           "workspace.active", "power.profile", "notifications.dnd"], ctx=self.fake.ctx())
        caps = snap["capabilities"]
        self.assertEqual(caps["audio.volume"]["value"], 30)
        self.assertIs(caps["audio.mute"]["value"], False)
        self.assertEqual(caps["apps.running"]["value"], ["firefox", "com.mitchellh.ghostty"])
        self.assertEqual(caps["workspace.active"]["value"], 2)
        self.assertEqual(caps["power.profile"]["value"], "balanced")
        self.assertEqual(sum(1 for c in self.fake.calls if c[:3] == ["hyprctl", "-j", "clients"]), 1)
        self.assertEqual(sum(1 for c in self.fake.calls if c[:2] == ["wpctl", "get-volume"]), 1)

    def test_file_backed_settings_use_cli_defaults(self):
        caps = A.snapshot(["dock.size", "dock.autohide", "bar.clock", "bar.visible", "titlebars.enabled",
                           "screensaver.enabled", "dock.visible", "appearance.corners"], ctx=self.fake.ctx())["capabilities"]
        vals = {k: v["value"] for k, v in caps.items()}
        self.assertEqual(vals, {"dock.size": "small", "dock.autohide": "off", "bar.clock": "24h", "bar.visible": True,
                                "titlebars.enabled": True, "screensaver.enabled": False, "dock.visible": True,
                                "appearance.corners": "theme"})
        cfg = self.tmp / "config/obuntu"
        cfg.mkdir(parents=True)
        (cfg / "bar.json").write_text(json.dumps({"clock": "12h", "secret": "x"}))
        (cfg / "dock-hidden").write_text("1\n")
        caps = A.snapshot(["bar.clock", "dock.visible"], ctx=self.fake.ctx())["capabilities"]
        self.assertEqual(caps["bar.clock"]["value"], "12h")
        self.assertIs(caps["dock.visible"]["value"], False)

    def test_missing_tool_is_unavailable_with_reason(self):
        self.fake.hide.add("wpctl")
        e = A.read("audio.volume", ctx=self.fake.ctx())
        self.assertFalse(e["available"])
        self.assertIn("not installed", e["reason"])

    def test_no_hyprland_is_unavailable(self):
        ctx = self.fake.ctx()
        ctx.env.pop("HYPRLAND_INSTANCE_SIGNATURE")
        e = A.read("windows.list", ctx=ctx)
        self.assertFalse(e["available"])
        self.assertIn("Hyprland", e["reason"])
        self.assertFalse(any(c[0] == "hyprctl" for c in self.fake.calls))

    def test_slow_read_times_out_not_the_snapshot(self):
        self.fake.slow["makoctl"] = 5.0
        ctx = self.fake.ctx(read_timeout=0.05)
        t0 = time.monotonic()
        snap = A.snapshot(["notifications.dnd", "audio.volume"], ctx=ctx)
        self.assertLess(time.monotonic() - t0, 1.0)
        self.assertFalse(snap["capabilities"]["notifications.dnd"]["available"])
        self.assertIn("timed out", snap["capabilities"]["notifications.dnd"]["reason"])
        self.assertTrue(snap["capabilities"]["audio.volume"]["available"])

    def test_snapshot_deadline(self):
        self.fake.slow["makoctl"] = 0.6
        t0 = time.monotonic()
        snap = A.snapshot(["notifications.dnd", "audio.volume"], ctx=self.fake.ctx(read_timeout=5), deadline=0.1)
        self.assertLess(time.monotonic() - t0, 0.5)
        self.assertEqual(snap["capabilities"]["notifications.dnd"], {"available": False, "reason": "timed out"})

    def test_broken_reader_degrades(self):
        cap = A.Capability("test.broken", "x", {"type": "boolean"}, lambda ctx: 1 / 0)
        A.register(cap)
        try:
            e = A.read("test.broken", ctx=self.fake.ctx())
            self.assertFalse(e["available"])
            self.assertIn("ZeroDivisionError", e["reason"])
        finally:
            A.REGISTRY.pop("test.broken")

    def test_default_browser_from_mimeapps(self):
        (self.tmp / "config").mkdir(parents=True, exist_ok=True)
        (self.tmp / "config/mimeapps.list").write_text(
            "[Added Associations]\nx-scheme-handler/https=a.desktop;\n[Default Applications]\n"
            "x-scheme-handler/https=zen.desktop;firefox.desktop;\n")
        self.assertEqual(A.read("apps.default_browser", ctx=self.fake.ctx())["value"], "zen.desktop")
        self.assertFalse(any(c[0] == "xdg-mime" for c in self.fake.calls))

    def test_battery_and_keyboard_meta(self):
        bat = self.tmp / "sys/class/power_supply/BAT0"
        bat.mkdir(parents=True)
        (bat / "capacity").write_text("81\n")
        (bat / "status").write_text("Charging\n")
        caps = A.snapshot(["power.battery", "keyboard.backlight"], ctx=self.fake.ctx())["capabilities"]
        self.assertEqual(caps["power.battery"]["value"], {"percent": 81, "status": "charging"})
        self.assertEqual(caps["keyboard.backlight"]["value"], 1)
        self.assertEqual(caps["keyboard.backlight"]["meta"], {"max": 2})

    def test_state_line_is_short_and_useful(self):
        line = A.state_line(ctx=self.fake.ctx())
        self.assertLess(len(line), 400)
        for part in ("volume=30%", "muted=no", "brightness=50%", "dnd=off", "workspace=2", "focused=firefox",
                     "running=firefox,com.mitchellh.ghostty", "set action"):
            self.assertIn(part, line)
        self.assertNotIn("jane", line)
        many = [{"class": f"app{i}.example.LongClassName"} for i in range(60)]
        line = A.state_line(windows=many, active_window={"class": "x"}, ctx=self.fake.ctx())
        self.assertLessEqual(len(line), 400)
        self.assertTrue(line.endswith("set action"))


class RedactionTests(Base):
    def test_names_hidden_by_default(self):
        caps = A.snapshot(["network.status", "network.vpn", "windows.list", "windows.focused", "display.monitors"],
                          ctx=self.fake.ctx())["capabilities"]
        blob = json.dumps(caps)
        for personal in ("Smith", "Work", "jane", "Jane", "Laptop Panel"):
            self.assertNotIn(personal, blob)
        self.assertEqual(caps["network.vpn"]["value"], {"connected": True, "count": 1, "active": [A.HIDDEN]})
        self.assertEqual([c["type"] for c in caps["network.status"]["value"]["connections"]], ["wifi", "vpn"])
        self.assertEqual(caps["windows.focused"]["value"]["class"], "firefox")

    def test_names_shown_for_local_callers(self):
        caps = A.snapshot(["network.status", "network.vpn", "windows.list"], include_names=True,
                          ctx=self.fake.ctx(include_names=True))["capabilities"]
        self.assertEqual(caps["network.vpn"]["value"]["active"], ["Work:VPN"])
        self.assertIn("Smith Family WiFi", json.dumps(caps))

    def test_wallpaper_file_hidden(self):
        cfg = self.tmp / "config/obuntu"
        cfg.mkdir(parents=True)
        (cfg / "appearance.json").write_text(json.dumps({"wallpaper": str(self.tmp / "Pictures/jane-and-kids.jpg")}))
        e = A.read("appearance.wallpaper", ctx=self.fake.ctx())
        self.assertEqual(e["value"], {"source": "custom", "file": A.HIDDEN})

    def test_vpn_change_result_hides_names(self):
        res = A.apply("network.vpn", "home wg", approved=True, ctx=self.fake.ctx())
        self.assertNotIn("Home", json.dumps(res))
        self.assertNotIn("Work", json.dumps(res))
        self.assertIn(["obuntu-vpn", "up", "Home WG"], self.fake.calls)  # real name only on the command line


class ApplyTests(Base):
    def test_set_verifies_before_and_after(self):
        res = A.apply("audio.volume", "40%", ctx=self.fake.ctx())
        self.assertEqual((res["ok"], res["verified"], res["before"], res["after"], res["changed"]), (True, True, 30, 40, True))
        self.assertIn(["wpctl", "set-volume", "-l", "1.0", A.SINK, "0.40"], self.fake.calls)
        self.assertEqual(self.fake.spawned, [])   # no obuntu-osd on PATH in the fake env

    def test_relative_and_words(self):
        ctx = self.fake.ctx()
        self.assertEqual(A.apply("audio.volume", "+10", ctx=ctx)["after"], 40)
        self.assertEqual(A.apply("audio.volume", "down", ctx=self.fake.ctx())["after"], 30)
        self.assertEqual(A.apply("audio.volume", "+500", ctx=self.fake.ctx())["after"], 100)  # relative clamps
        self.assertIn("out of range", A.apply("audio.volume", "150", ctx=self.fake.ctx())["error"])
        self.assertEqual(A.apply("notifications.dnd", "toggle", ctx=self.fake.ctx())["after"], True)
        self.assertEqual(A.apply("power.profile", "battery saver", ctx=self.fake.ctx())["after"], "power-saver")
        self.assertIn(["obuntu-power", "set", "power-saver"], self.fake.calls)

    def test_poll_until_it_shows_up(self):
        self.fake.lag = 3
        ctx = self.fake.ctx()
        res = A.apply("notifications.dnd", True, ctx=ctx)
        self.assertTrue(res["verified"])
        self.assertTrue(res["ok"])
        self.assertGreater(ctx.clock(), 0)       # it waited (fake clock), then saw the change

    def test_not_verified_when_nothing_changes(self):
        self.fake.ignore_sets = True
        ctx = self.fake.ctx()
        res = A.apply("display.brightness", 80, ctx=ctx)
        self.assertFalse(res["ok"])
        self.assertFalse(res["verified"])
        self.assertEqual((res["before"], res["after"]), (50, 50))
        self.assertIn("did not show up", res["error"])
        self.assertGreaterEqual(ctx.clock(), A.REGISTRY["display.brightness"].settle)

    def test_already_set_runs_nothing(self):
        res = A.apply("audio.mute", "off", ctx=self.fake.ctx())
        self.assertEqual((res["ok"], res["verified"], res["changed"]), (True, True, False))
        self.assertFalse(any(c[:2] == ["wpctl", "set-mute"] for c in self.fake.calls))

    def test_dry_run_changes_nothing(self):
        res = A.apply("audio.volume", 70, dry_run=True, ctx=self.fake.ctx())
        self.assertTrue(res["dry_run"])
        self.assertEqual(self.fake.s["volume"], 30)
        self.assertFalse(any(c[:2] == ["wpctl", "set-volume"] for c in self.fake.calls))

    def test_confirm_class_blocked_without_approval(self):
        res = A.apply("network.wifi", "off", ctx=self.fake.ctx())
        self.assertFalse(res["ok"])
        self.assertTrue(res["needs_approval"])
        self.assertTrue(self.fake.s["wifi"])
        self.assertFalse(any(c[0] == "obuntu-network" for c in self.fake.calls))
        res = A.apply("network.wifi", "off", approved=True, ctx=self.fake.ctx())
        self.assertTrue(res["ok"] and res["verified"])
        self.assertIn(["obuntu-network", "radio", "wifi", "off"], self.fake.calls)

    def test_confirm_dynamic_safe_direction(self):
        self.fake.s["wifi"] = False
        res = A.apply("network.wifi", "on", ctx=self.fake.ctx())
        self.assertTrue(res["ok"])
        self.assertEqual(res["safety"], A.SAFE)

    def test_cli_failure_reported(self):
        def runner(argv, timeout):
            if argv[0] == "obuntu-dock":
                return A.Result(2, "", "usage: obuntu-dock set size small|medium|large")
            return self.fake.run(argv, timeout)
        ctx = self.fake.ctx()
        ctx.runner = runner
        res = A.apply("dock.size", "large", ctx=ctx)
        self.assertFalse(res["ok"])
        self.assertIn("obuntu-dock said", res["error"])

    def test_invalid_values(self):
        for cid, val in (("dock.size", "huge"), ("audio.mute", "maybe"), ("audio.volume", "loud"),
                         ("bar.world_tz", "../../etc/passwd"), ("apps.default_browser", "rm -rf /"),
                         ("appearance.wallpaper", "relative.png"), ("network.vpn", "nonexistent")):
            with self.subTest(cid):
                res = A.apply(cid, val, approved=True, ctx=self.fake.ctx())
                self.assertFalse(res["ok"])
                self.assertTrue(res["error"].startswith(("invalid value", "unavailable")), res)
        self.assertFalse(any(c[0].startswith("obuntu-") for c in self.fake.calls))

    def test_cli_commands_match_the_existing_tools(self):
        (self.tmp / "config").mkdir(parents=True, exist_ok=True)
        (self.tmp / "config/mimeapps.list").write_text("[Default Applications]\nx-scheme-handler/https=brave.desktop;\n")
        expected = {
            ("dock.autohide", "smart"): ["obuntu-dock", "set", "autohide", "smart"],
            ("bar.seconds", "on"): ["obuntu-bar", "set", "seconds", "true"],
            ("bar.world_tz", "off"): None,   # already off: nothing runs
            ("titlebars.enabled", "off"): ["obuntu-titlebars", "off"],
            ("screensaver.enabled", "on"): ["obuntu-screensaver", "on"],
            ("power.keep_awake", "on"): ["obuntu-awake", "force", "on"],
            ("appearance.corners", "sharp"): ["obuntu-toggle", "corners", "sharp", "--quiet"],
            ("display.night_light", "on"): ["obuntu-toggle", "nightlight"],
            ("workspace.active", 4): ["hyprctl", "dispatch", "workspace", "4"],
            ("apps.default_browser", "firefox"): ["obuntu-default-apps", "set", "browser", "firefox.desktop"],
        }
        for (cid, val), argv in expected.items():
            with self.subTest(cid):
                self.fake.calls.clear()
                A.apply(cid, val, ctx=self.fake.ctx())
                if argv is None:
                    self.assertFalse(any(c[0].startswith("obuntu-") for c in self.fake.calls))
                else:
                    self.assertIn(argv, self.fake.calls)

    def test_theme_and_mode(self):
        (self.tmp / "themes/tokyo-night").mkdir(parents=True)
        (self.tmp / "themes/tokyo-night/colors.toml").write_text("[colors]\n")
        st = self.tmp / "state/obuntu"
        st.mkdir(parents=True)
        (st / "current-theme").write_text("obuntu-dark\n")
        cur = self.tmp / "config/obuntu/current"
        cur.mkdir(parents=True)
        (cur / "shell.json").write_text(json.dumps({"appearance": "dark"}))
        e = A.read("appearance.theme", ctx=self.fake.ctx())
        self.assertEqual((e["value"], e["meta"]["available"]), ("obuntu-dark", ["tokyo-night"]))
        self.assertIn("no theme called", A.apply("appearance.theme", "nope", ctx=self.fake.ctx())["error"])
        res = A.apply("appearance.mode", "light mode", ctx=self.fake.ctx())  # fake CLI does not write shell.json
        self.assertIn(["obuntu-theme-set", "--mode", "light"], self.fake.calls)
        self.assertFalse(res["verified"])
        self.assertEqual(A.apply("appearance.mode", "toggle", dry_run=True, ctx=self.fake.ctx())["value"], "light")


class DefaultTerminalTests(Base):
    """apps.default_terminal: readable on a fresh account (the effective default), settable."""

    def _ctx_with(self, *binaries: str) -> A.Ctx:
        bindir = self.tmp / "bin"
        bindir.mkdir(exist_ok=True)
        for b in binaries:
            f = bindir / b
            f.write_text("#!/bin/sh\n")
            f.chmod(0o755)
        ctx = self.fake.ctx()
        ctx.env["PATH"] = str(bindir)
        return ctx

    def test_fresh_account_reads_installed_ghostty(self):
        ctx = self._ctx_with("ghostty", "foot")
        self.assertEqual(A.read("apps.default_terminal", ctx=ctx)["value"], "com.mitchellh.ghostty.desktop")

    def test_foot_is_the_default_when_ghostty_is_missing(self):
        self.assertEqual(A.read("apps.default_terminal", ctx=self._ctx_with("foot"))["value"], "foot.desktop")

    def test_no_supported_terminal_is_unavailable(self):
        e = A.read("apps.default_terminal", ctx=self._ctx_with("xterm"))
        self.assertFalse(e["available"])
        self.assertIn("no default terminal", e["reason"])

    def test_saved_choice_beats_the_fallback(self):
        (self.tmp / "config/obuntu").mkdir(parents=True)
        (self.tmp / "config/obuntu/defaults.json").write_text('{"terminal": "foot.desktop"}')
        self.assertEqual(A.read("apps.default_terminal", ctx=self._ctx_with("ghostty"))["value"], "foot.desktop")

    def test_setter_is_wired_on_a_fresh_account(self):
        ctx = self._ctx_with("ghostty", "foot")
        A.apply("apps.default_terminal", "foot", ctx=ctx)
        self.assertIn(["obuntu-default-apps", "set", "terminal", "foot.desktop"], self.fake.calls)


class IntentAndSummaryTests(Base):
    def test_match_intent(self):
        cases = {
            "dark mode": ("appearance.mode", "dark"), "Switch to light theme.": ("appearance.mode", "light"),
            "volume 40%": ("audio.volume", 40), "set the volume to 25": ("audio.volume", 25),
            "mute": ("audio.mute", True), "unmute the sound": ("audio.mute", False),
            "brightness 70": ("display.brightness", 70), "turn on do not disturb": ("notifications.dnd", True),
            "dnd off": ("notifications.dnd", False), "night light on": ("display.night_light", True),
            "power saver mode": ("power.profile", "power-saver"), "go to workspace 3": ("workspace.active", 3),
        }
        for text, want in cases.items():
            self.assertEqual(A.match_intent(text), want, text)
        for text in ("open Teams", "turn the volume down a bit then open firefox", "dark mode for vscode please",
                     "mute John on Teams"):
            self.assertIsNone(A.match_intent(text), text)

    def test_summary(self):
        res = A.apply("audio.volume", 40, ctx=self.fake.ctx())
        self.assertEqual(A.summarize_result(res), "audio.volume: 30 -> 40 (verified)")
        res = A.apply("network.wifi", "off", ctx=self.fake.ctx())
        self.assertIn("approval", A.summarize_result(res))


class PilotIntegrationTests(Base):
    def test_safety_gate_uses_capability_class(self):
        from computer.safety import classify_action_safety
        gated, why = classify_action_safety("set", {"target": "network.wifi", "text": "off"})
        self.assertTrue(gated)
        self.assertIn("approval", why)
        self.assertEqual(classify_action_safety("set", {"target": "audio.volume", "text": "40"}), (False, ""))
        self.assertTrue(classify_action_safety("set", {"target": "made.up", "text": "1"})[0])

    def test_jsonplan_set_action(self):
        from computer.providers import Observation, jsonplan
        self.assertIn("set", jsonplan.action_schema("elements")["properties"]["action"]["enum"])
        self.assertIn("set", jsonplan.action_schema("pixels")["properties"]["action"]["enum"])
        self.assertIn('"action":"set"', jsonplan.ELEMENTS_SYSTEM)
        self.assertIn("audio.volume", jsonplan.PIXELS_SYSTEM)
        obj = jsonplan.parse_reply('{"action":"set","capability":"audio.volume","value":40,"say":"Volume"}')
        act = jsonplan.to_action(obj, Observation(), mode="elements")
        self.assertEqual((act.kind, act.target, act.text), ("set", "audio.volume", "40"))
        self.assertEqual(act.to_agent_action()["action"], "set")
        act = jsonplan.to_action(jsonplan.parse_reply('{"action":"set_setting","target":"notifications.dnd","value":true}'),
                                 Observation(), mode="pixels")
        self.assertEqual((act.kind, act.target, act.text), ("set", "notifications.dnd", "on"))

    def test_anthropic_custom_tool(self):
        from computer.providers import Observation, Session
        from computer.providers.anthropic import SET_TOOL, AnthropicComputerUse
        be = AnthropicComputerUse(key_lookup=lambda _p: "k")
        tools = be.tools()
        self.assertEqual(tools[0]["type"], "computer_toolset_20260801")
        self.assertEqual(tools[-1]["name"], SET_TOOL)
        self.assertIn("cache_control", tools[-1])
        sess = Session(goal="g", provider_id=be.id, model=be.model)
        res = be.parse_response(sess, {"content": [{"type": "tool_use", "id": "t1", "name": SET_TOOL,
                                                    "input": {"capability": "audio.volume", "value": "40"}}],
                                       "stop_reason": "tool_use"}, Observation())
        self.assertEqual((res.actions[0].kind, res.actions[0].target, res.actions[0].text), ("set", "audio.volume", "40"))
        sess.pending = res.actions
        from computer.providers import ActionOutcome
        sess.outcomes = [ActionOutcome("t1", ok=True, detail="SET audio.volume: 30 -> 40 (verified)")]
        msgs = be.build_messages(sess, Observation())
        block = msgs[-1]["content"][0]
        self.assertNotIn("toolset_name", block)
        self.assertIn("30 -> 40", block["content"][0]["text"])

    def test_session_history_carries_verified_result(self):
        from computer.providers import ActionOutcome, PilotAction, Session
        sess = Session(goal="g", provider_id="text", model="")
        sess.pending = [PilotAction(kind="set", target="audio.volume", text="40", call_id="c1")]
        sess.record([ActionOutcome("c1", ok=True, detail="SET audio.volume: 30 -> 40 (verified)")])
        self.assertIn("30 -> 40 (verified)", sess.history[-1])


if __name__ == "__main__":
    unittest.main()
