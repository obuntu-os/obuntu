"""Unit tests for Aero Snap (magnetic edge & corner tiling) and Aero Shake
(shake-to-minimise-others & restore) in Obuntu.

Run: cd overlay/usr/local/lib/obuntu && python3 -m unittest -v desktop.window_gestures_tests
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
import shutil
import time
import subprocess
import socket
import sys
import tempfile
import threading
import unittest
from contextlib import redirect_stdout

LIB = pathlib.Path(__file__).resolve().parents[1]  # .../overlay/usr/local/lib/obuntu
ROOT = LIB.parents[4]
SHARE = ROOT / "overlay/usr/share/obuntu"
BIN = ROOT / "overlay/usr/local/bin"

sys.path.insert(0, str(LIB))
from desktop import window_gestures as wg  # noqa: E402
from desktop import window_layout as wl  # noqa: E402


def load_obuntu_window():
    path = BIN / "obuntu-window"
    loader = importlib.machinery.SourceFileLoader("obuntu_window_gestures_mod", str(path))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


class FakeHypr:
    """In-memory stand-in for HyprSocket recording every batch/dispatch."""

    def __init__(self, *, active=None, cursor=None, clients=None, monitors=None):
        self.active = active or {}
        self.cursor = cursor or {"x": 500, "y": 500}
        self.clients = clients if clients is not None else []
        self.monitors = monitors if monitors is not None else [
            {"id": 0, "focused": True, "x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0,
             "reserved": [0, 32, 0, 48], "activeWorkspace": {"id": 1, "name": "1"}}
        ]
        self.batches: list[list[str]] = []
        self.dispatches: list[tuple[str, str]] = []

    def query(self, cmd: str):
        if cmd == "activewindow":
            return dict(self.active) if self.active else {}
        if cmd == "cursorpos":
            return dict(self.cursor)
        if cmd == "clients":
            return [dict(c) for c in self.clients]
        if cmd == "monitors":
            return [dict(m) for m in self.monitors]
        return None

    def dispatch(self, dispatcher: str, args: str = "") -> str:
        self.dispatches.append((dispatcher, args))
        return "ok"

    def batch(self, commands: list[str]) -> str:
        self.batches.append(list(commands))
        return "ok"


class FakeOverlay:
    def __init__(self):
        self.events: list[tuple] = []

    def show(self, x: int, y: int, w: int, h: int, label: str) -> None:
        self.events.append(("show", x, y, w, h, label))

    def hide(self) -> None:
        self.events.append(("hide",))


class SnapZoneDetectionTests(unittest.TestCase):
    def test_all_snap_zones_and_center_none(self):
        # 1920x1080 monitor with 32px top bar and 48px dock -> usable (0, 32, 1920, 1000)
        area = (0, 32, 1920, 1000)
        raw = (0, 0, 1920, 1080)

        # Center returns None
        self.assertIsNone(wg.detect_snap_zone(960, 500, area, raw_area=raw))
        self.assertIsNone(wg.detect_snap_zone(960, 1030, area, raw_area=raw))  # bottom center is NOT a zone
        self.assertIsNone(wg.detect_snap_zone(960, 1079, area, raw_area=raw))  # bottom center over dock -> None

        # Pure edges (default threshold = 32 px)
        self.assertEqual(wg.detect_snap_zone(5, 500, area, raw_area=raw), "left")
        self.assertEqual(wg.detect_snap_zone(32, 500, area, raw_area=raw), "left")
        self.assertIsNone(wg.detect_snap_zone(33, 500, area, raw_area=raw))

        self.assertEqual(wg.detect_snap_zone(1915, 500, area, raw_area=raw), "right")
        self.assertEqual(wg.detect_snap_zone(1887, 500, area, raw_area=raw), "right")
        self.assertIsNone(wg.detect_snap_zone(1886, 500, area, raw_area=raw))

        self.assertEqual(wg.detect_snap_zone(960, 40, area, raw_area=raw), "maximize")
        self.assertEqual(wg.detect_snap_zone(960, 64, area, raw_area=raw), "maximize")
        self.assertIsNone(wg.detect_snap_zone(960, 65, area, raw_area=raw))

        # Explicit custom threshold remains respected
        self.assertEqual(wg.detect_snap_zone(18, 500, area, threshold_px=18, raw_area=raw), "left")
        self.assertIsNone(wg.detect_snap_zone(19, 500, area, threshold_px=18, raw_area=raw))

        # Four corners (triggered along either adjacent edge within corner_band=140)
        self.assertEqual(wg.detect_snap_zone(5, 100, area, raw_area=raw), "top-left")
        self.assertEqual(wg.detect_snap_zone(100, 40, area, raw_area=raw), "top-left")

        self.assertEqual(wg.detect_snap_zone(1915, 100, area, raw_area=raw), "top-right")
        self.assertEqual(wg.detect_snap_zone(1820, 40, area, raw_area=raw), "top-right")

        self.assertEqual(wg.detect_snap_zone(5, 950, area, raw_area=raw), "bottom-left")
        self.assertEqual(wg.detect_snap_zone(100, 1025, area, raw_area=raw), "bottom-left")

        self.assertEqual(wg.detect_snap_zone(1915, 950, area, raw_area=raw), "bottom-right")
        self.assertEqual(wg.detect_snap_zone(1820, 1025, area, raw_area=raw), "bottom-right")

    def test_slamming_cursor_over_top_bar_and_dock(self):
        area = (0, 32, 1920, 1000)
        raw = (0, 0, 1920, 1080)

        # Over the top bar (y = 0)
        self.assertEqual(wg.detect_snap_zone(960, 0, area, raw_area=raw), "maximize")
        self.assertEqual(wg.detect_snap_zone(960, 0, area), "maximize")
        self.assertEqual(wg.detect_snap_zone(60, 0, area, raw_area=raw), "top-left")
        self.assertEqual(wg.detect_snap_zone(1860, 0, area, raw_area=raw), "top-right")

        # Over the bottom dock (y = mon_h - 1 = 1079)
        self.assertEqual(wg.detect_snap_zone(60, 1079, area, raw_area=raw), "bottom-left")
        self.assertEqual(wg.detect_snap_zone(60, 1079, area), "bottom-left")
        self.assertEqual(wg.detect_snap_zone(1860, 1079, area, raw_area=raw), "bottom-right")
        self.assertEqual(wg.detect_snap_zone(1860, 1079, area), "bottom-right")

    def test_multi_monitor_nonzero_offset(self):
        # Secondary monitor placed at x=1920, y=0 (1920x1080, top bar 32, dock 48)
        area = (1920, 32, 1920, 1000)
        raw = (1920, 0, 1920, 1080)

        self.assertEqual(wg.detect_snap_zone(1925, 500, area, raw_area=raw), "left")
        self.assertEqual(wg.detect_snap_zone(3835, 500, area, raw_area=raw), "right")
        self.assertEqual(wg.detect_snap_zone(2880, 0, area, raw_area=raw), "maximize")
        self.assertEqual(wg.detect_snap_zone(1930, 80, area, raw_area=raw), "top-left")
        self.assertEqual(wg.detect_snap_zone(3820, 0, area, raw_area=raw), "top-right")
        self.assertEqual(wg.detect_snap_zone(1950, 1079, area, raw_area=raw), "bottom-left")
        self.assertEqual(wg.detect_snap_zone(3800, 1079, area, raw_area=raw), "bottom-right")
        self.assertIsNone(wg.detect_snap_zone(2880, 540, area, raw_area=raw))
        # Cursor on monitor 0 returns None for monitor 1's raw_area
        self.assertIsNone(wg.detect_snap_zone(5, 500, area, raw_area=raw))

    def test_window_edge_push_snap_zones_and_backwards_compat(self):
        area = (0, 32, 1920, 1000)
        raw = (0, 0, 1920, 1080)

        # Grabbing center of a wide window (1300x800) and pushing past left boundary (at_x <= -8)
        self.assertEqual(
            wg.detect_snap_zone(640, 500, area, raw_area=raw, win_rect=(-8, 120, 1300, 800)),
            "left",
        )
        self.assertEqual(
            wg.detect_snap_zone(640, 100, area, raw_area=raw, win_rect=(-12, 120, 1300, 800)),
            "top-left",
        )
        self.assertEqual(
            wg.detect_snap_zone(640, 950, area, raw_area=raw, win_rect=(-12, 120, 1300, 800)),
            "bottom-left",
        )
        # Barely past (-7 > -8) does not false-fire when cursor is in center
        self.assertIsNone(
            wg.detect_snap_zone(640, 500, area, raw_area=raw, win_rect=(-7, 120, 1300, 800))
        )

        # Pushing wide window past right boundary (at_x + w >= 1928)
        self.assertEqual(
            wg.detect_snap_zone(1280, 500, area, raw_area=raw, win_rect=(628, 120, 1300, 800)),
            "right",
        )
        self.assertEqual(
            wg.detect_snap_zone(1280, 100, area, raw_area=raw, win_rect=(640, 120, 1300, 800)),
            "top-right",
        )
        self.assertEqual(
            wg.detect_snap_zone(1280, 950, area, raw_area=raw, win_rect=(640, 120, 1300, 800)),
            "bottom-right",
        )
        self.assertIsNone(
            wg.detect_snap_zone(1280, 500, area, raw_area=raw, win_rect=(627, 120, 1300, 800))
        )

        # Pushing window top past usable_y - 6 (26) -> maximize
        self.assertEqual(
            wg.detect_snap_zone(960, 400, area, raw_area=raw, win_rect=(310, 26, 1300, 800)),
            "maximize",
        )
        self.assertIsNone(
            wg.detect_snap_zone(960, 400, area, raw_area=raw, win_rect=(310, 27, 1300, 800))
        )

        # Backwards compatibility: win_rect=None matches cursor-only behaviour
        self.assertIsNone(wg.detect_snap_zone(640, 500, area, raw_area=raw, win_rect=None))


class ShakeDetectorTests(unittest.TestCase):
    def test_valid_three_reversal_horizontal_shake_fires(self):
        det = wg.ShakeDetector()
        # Start -> Right -> Left -> Right -> Left (4 legs = 3 reversals) within 0.6s
        points = [
            (500, 300, 1.00),
            (565, 304, 1.15),  # leg 1 (+65)
            (490, 298, 1.30),  # leg 2 (-75, rev 1)
            (560, 305, 1.45),  # leg 3 (+70, rev 2)
            (485, 301, 1.60),  # leg 4 (-75, rev 3) -> FIRE
        ]
        fired = [det.add_sample(x, y, t) for x, y, t in points]
        self.assertEqual(fired, [False, False, False, False, True])

    def test_two_reversals_does_not_fire(self):
        det = wg.ShakeDetector()
        points = [
            (500, 300, 1.00),
            (570, 300, 1.15),  # leg 1
            (490, 300, 1.30),  # leg 2 (rev 1)
            (570, 300, 1.45),  # leg 3 (rev 2)
        ]
        self.assertFalse(any(det.add_sample(x, y, t) for x, y, t in points))

    def test_small_jitter_below_42px_does_not_fire(self):
        det = wg.ShakeDetector()
        points = [
            (500, 300, 1.00),
            (535, 300, 1.10),
            (500, 300, 1.20),
            (538, 300, 1.30),
            (500, 300, 1.40),
            (535, 300, 1.50),
            (500, 300, 1.60),
        ]
        self.assertFalse(any(det.add_sample(x, y, t) for x, y, t in points))

    def test_diagonal_and_vertical_drag_does_not_fire(self):
        det = wg.ShakeDetector()
        # Large monotonic vertical sweep while zig-zagging horizontally
        points = [
            (500, 100, 1.00),
            (550, 200, 1.15),
            (500, 300, 1.30),
            (550, 400, 1.45),
            (500, 500, 1.60),  # y_span=400 > max(120, 0.75 * 200 = 150)
        ]
        self.assertFalse(any(det.add_sample(x, y, t) for x, y, t in points))

        # Pure vertical shake
        det.reset(clear_cooldown=True)
        vpoints = [
            (500, 300, 2.00),
            (505, 420, 2.10),
            (498, 280, 2.20),
            (504, 430, 2.30),
            (497, 270, 2.40),
        ]
        self.assertFalse(any(det.add_sample(x, y, t) for x, y, t in vpoints))

    def test_slow_movement_outside_850ms_window_does_not_fire(self):
        det = wg.ShakeDetector()
        # 4 legs spanning 1.2s (> 0.85s rolling window)
        points = [
            (500, 300, 1.00),
            (580, 300, 1.30),
            (490, 300, 1.60),
            (580, 300, 1.90),
            (490, 300, 2.20),
        ]
        self.assertFalse(any(det.add_sample(x, y, t) for x, y, t in points))

    def test_cooldown_prevents_double_fire_and_allows_after_1_2s(self):
        det = wg.ShakeDetector()
        # First shake fires at t=1.60
        for x, t in [(500, 1.00), (570, 1.15), (490, 1.30), (570, 1.45)]:
            self.assertFalse(det.add_sample(x, 300, t))
        self.assertTrue(det.add_sample(490, 300, 1.60))

        # Immediate continuation within 1.2s cooldown must NOT fire
        for x, t in [(570, 1.75), (490, 1.90), (570, 2.05), (490, 2.20), (570, 2.35), (490, 2.50)]:
            self.assertFalse(det.add_sample(x, 300, t))

        # Fresh shake starting after t = 1.60 + 1.20 = 2.80 DOES fire
        self.assertFalse(det.add_sample(500, 300, 2.85))
        self.assertFalse(det.add_sample(570, 300, 3.00))
        self.assertFalse(det.add_sample(490, 300, 3.15))
        self.assertFalse(det.add_sample(570, 300, 3.30))
        self.assertTrue(det.add_sample(490, 300, 3.45))

    def test_reset_clears_trajectory_cleanly(self):
        det = wg.ShakeDetector()
        det.add_sample(500, 300, 1.00)
        det.add_sample(570, 300, 1.15)
        det.add_sample(490, 300, 1.30)
        det.add_sample(570, 300, 1.45)
        det.reset()
        # One more move would have completed 3rd reversal if reset didn't clear
        self.assertFalse(det.add_sample(490, 300, 1.55))


class ShakeMinimizeAndRestoreTests(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="obuntu-gestures-shake-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.state_file = self.tmp / "shake-state.json"

    def test_first_shake_minimizes_eligible_others_and_second_shake_restores(self):
        clients = [
            {"address": "0xself", "title": "Editor", "class": "code", "workspace": {"id": 1, "name": "1"},
             "mapped": True, "hidden": False, "pinned": False, "fullscreen": 0},
            {"address": "0xother1", "title": "Terminal", "class": "foot", "workspace": {"id": 1, "name": "1"},
             "mapped": True, "hidden": False, "pinned": False, "fullscreen": 0},
            {"address": "0xother2", "title": "Browser", "class": "firefox", "workspace": {"id": 1, "name": "1"},
             "mapped": True, "hidden": False, "pinned": False, "fullscreen": 1},
            {"address": "0xpip", "title": "PiP", "class": "firefox", "workspace": {"id": 1, "name": "1"},
             "mapped": True, "hidden": False, "pinned": True, "fullscreen": 0},
            {"address": "0xfull", "title": "Game", "class": "game", "workspace": {"id": 1, "name": "1"},
             "mapped": True, "hidden": False, "pinned": False, "fullscreen": 2},
            {"address": "0xws2", "title": "Mail", "class": "mail", "workspace": {"id": 2, "name": "2"},
             "mapped": True, "hidden": False, "pinned": False, "fullscreen": 0},
            {"address": "0xunmapped", "title": "Ghost", "class": "ghost", "workspace": {"id": 1, "name": "1"},
             "mapped": False, "hidden": False, "pinned": False, "fullscreen": 0},
        ]
        hypr = FakeHypr(clients=clients)
        notifs: list[tuple[str, str]] = []

        # First shake -> minimizes only 0xother1 and 0xother2
        res1 = wg.toggle_shake_minimize(
            "0xself",
            1,
            hypr=hypr,
            state_path=self.state_file,
            notify_fn=lambda t, b: notifs.append((t, b)),
        )
        self.assertEqual(res1["action"], "minimized")
        self.assertEqual(res1["windows"], ["0xother1", "0xother2"])
        self.assertEqual(len(hypr.batches), 1)
        cmds = hypr.batches[0]
        self.assertIn("dispatch movetoworkspacesilent special:minimized,address:0xother1", cmds)
        self.assertIn("dispatch movetoworkspacesilent special:minimized,address:0xother2", cmds)
        self.assertIn("dispatch alterzorder top,address:0xself", cmds)
        for skipped in ("0xself", "0xpip", "0xfull", "0xws2", "0xunmapped"):
            self.assertFalse(any(f"special:minimized,address:{skipped}" in c for c in cmds))
        self.assertEqual(notifs[-1][0], "Focused Editor")
        self.assertIn("2 other windows", notifs[-1][1])

        saved = wg.load_shake_state(self.state_file)
        self.assertEqual(saved["0xself"]["ws"], 1)
        self.assertEqual(saved["0xself"]["windows"], ["0xother1", "0xother2"])

        # Simulate Hyprland having moved those two to special:minimized
        for c in hypr.clients:
            if c["address"] in ("0xother1", "0xother2"):
                c["workspace"] = {"id": -98, "name": "special:minimized"}

        # Second shake -> restores exact two windows and keeps 0xself on top
        res2 = wg.toggle_shake_minimize(
            "0xself",
            1,
            hypr=hypr,
            state_path=self.state_file,
            notify_fn=lambda t, b: notifs.append((t, b)),
        )
        self.assertEqual(res2["action"], "restored")
        self.assertEqual(res2["windows"], ["0xother1", "0xother2"])
        cmds2 = hypr.batches[1]
        self.assertIn("dispatch movetoworkspacesilent 1,address:0xother1", cmds2)
        self.assertIn("dispatch movetoworkspacesilent 1,address:0xother2", cmds2)
        self.assertIn("dispatch alterzorder top,address:0xself", cmds2)
        self.assertEqual(notifs[-1], ("Windows restored", "Restored 2 windows"))
        self.assertNotIn("0xself", wg.load_shake_state(self.state_file))


class StoppingTests(unittest.TestCase):
    def test_it_stops_at_once_when_no_window_is_in_front(self):
        """Without a window it waits for the next event without end: the request to stop must still get through."""
        run = pathlib.Path(tempfile.mkdtemp(prefix="og-", dir="/tmp"))        # short: a socket path has a length limit
        self.addCleanup(shutil.rmtree, run, True)
        home = run / "hypr" / "x"
        home.mkdir(parents=True)
        asked = threading.Event()

        def serve(name, answer):
            srv = socket.socket(socket.AF_UNIX)
            srv.bind(str(home / name))
            srv.listen(8)
            self.addCleanup(srv.close)

            def loop():
                keep = []
                while True:
                    try:
                        c, _ = srv.accept()
                    except OSError:
                        return
                    if not answer:
                        keep.append(c)
                        continue
                    with c:
                        c.recv(4096)
                        c.sendall(b"{}")
                    asked.set()
            threading.Thread(target=loop, daemon=True).start()

        serve(".socket.sock", True)
        serve(".socket2.sock", False)
        env = {**os.environ, "XDG_RUNTIME_DIR": str(run), "HYPRLAND_INSTANCE_SIGNATURE": "x", "XDG_CONFIG_HOME": str(run / "c"),
               "HOME": str(run), "XDG_STATE_HOME": str(run / "s"), "PYTHONPATH": str(pathlib.Path(wg.__file__).resolve().parents[1])}
        (run / "c/obuntu").mkdir(parents=True)
        (run / "c/obuntu/window-layout.conf").write_text("# obuntu-layout: freedom\n")
        p = subprocess.Popen([sys.executable, "-c", "from desktop import window_gestures as w; raise SystemExit(w.run_daemon())"], env=env)
        self.addCleanup(p.kill)
        self.assertTrue(asked.wait(10), "it never asked for the window")
        time.sleep(0.5)
        self.assertIsNone(p.poll())
        began = time.monotonic()
        p.terminate()
        self.assertEqual(p.wait(timeout=5), 0)
        self.assertLess(time.monotonic() - began, 2)


class PreSnapRestoreAndControllerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="obuntu-gestures-ctrl-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.cfg_file = self.tmp / "window-gestures.json"
        self.snap_file = self.tmp / "snap-state.json"
        self.shake_file = self.tmp / "shake-state.json"
        self.layout_file = self.tmp / "window-layout.conf"
        self.now = 10.0

    def _clock(self) -> float:
        return self.now

    def test_rests_while_the_mouse_is_still_and_misses_no_drag(self):
        win = {"address": "0xwin", "title": "Notes", "class": "notes", "monitor": 0, "workspace": {"id": 1, "name": "1"},
               "floating": True, "fullscreen": 0, "at": [400, 200], "size": [1100, 720]}
        hypr = FakeHypr(active=win, cursor={"x": 950, "y": 215}, clients=[win])
        overlay, asked = FakeOverlay(), []
        real = hypr.query
        hypr.query = lambda cmd: asked.append(cmd) or real(cmd)
        ctrl = wg.GestureController(hypr, overlay=overlay, notify_fn=lambda *a: None, config_file=self.cfg_file,
                                    snap_state_file=self.snap_file, shake_state_file=self.shake_file,
                                    layout_conf_file=self.layout_file, is_locked_fn=lambda: False, clock_fn=self._clock)

        def run(seconds):
            end, last = self.now + seconds, None
            while self.now < end:
                last = ctrl.poll_once()
                self.now += last
            return last

        self.assertEqual(run(8), wg.REST_POLL_S)
        asked.clear()
        run(10)
        self.assertEqual((set(asked), len(asked)), ({"cursorpos"}, 20))
        # a shortcut moved the window while the mouse stayed put: when the mouse moves later, that is no drag
        hypr.active["at"] = [12, 200]
        hypr.cursor = {"x": 700, "y": 300}
        self.assertEqual(ctrl.poll_once(), wg.IDLE_POLL_S)
        self.assertFalse(ctrl.dragging)
        # and a real drag right after waking is seen at once
        self.now += wg.IDLE_POLL_S
        hypr.active["at"], hypr.cursor = [6, 260], {"x": 5, "y": 500}
        self.assertEqual(ctrl.poll_once(), wg.DRAG_POLL_S)
        self.assertEqual(overlay.events[-1][5], "Left Half")
        # the mouse keeps moving without a drag: it stays awake
        self.now += 1
        run(1)
        for i in range(40):
            hypr.cursor = {"x": 300 + i, "y": 500}
            self.assertEqual(ctrl.poll_once(), wg.IDLE_POLL_S)
            self.now += wg.IDLE_POLL_S
        # another window gets the focus while it rests
        run(8)
        self.assertTrue(ctrl.resting)
        # staying still past DEEP_REST_AFTER_S backs off further to save idle wakeups
        self.assertEqual(run(wg.DEEP_REST_AFTER_S + 2), wg.DEEP_REST_POLL_S)
        ctrl.handle_hypr_event("activewindowv2>>win")
        self.assertFalse(ctrl.resting)

    def test_drag_to_edge_shows_preview_and_snaps_on_release_then_drag_out_restores(self):
        win = {
            "address": "0xwin",
            "title": "Notes",
            "class": "notes",
            "monitor": 0,
            "workspace": {"id": 1, "name": "1"},
            "floating": True,
            "fullscreen": 0,
            "at": [400, 200],
            "size": [1100, 720],
        }
        hypr = FakeHypr(active=win, cursor={"x": 950, "y": 215}, clients=[win])
        overlay = FakeOverlay()
        ctrl = wg.GestureController(
            hypr,
            overlay=overlay,
            notify_fn=lambda *a: None,
            config_file=self.cfg_file,
            snap_state_file=self.snap_file,
            shake_state_file=self.shake_file,
            layout_conf_file=self.layout_file,
            is_locked_fn=lambda: False,
            clock_fn=self._clock,
        )

        # Initial idle poll registers floating window
        self.assertEqual(ctrl.poll_once(), wg.IDLE_POLL_S)

        # Drag window toward left edge -> switches to 30 ms drag cadence & shows Left Half preview
        self.now += 0.03
        hypr.active["at"] = [12, 200]
        hypr.cursor = {"x": 10, "y": 500}
        self.assertEqual(ctrl.poll_once(), wg.DRAG_POLL_S)
        self.assertEqual(len(overlay.events), 1)
        self.assertEqual(overlay.events[-1][0], "show")
        self.assertEqual(overlay.events[-1][5], "Left Half")

        # Staying in same zone must NOT spam IPC
        self.now += 0.03
        hypr.active["at"] = [8, 210]
        hypr.cursor = {"x": 8, "y": 510}
        ctrl.poll_once()
        self.assertEqual(len(overlay.events), 1)

        # Briefly pausing at the edge (120 ms < 180 ms DROP_SETTLE_S) with stationary cursor must NOT snap yet
        self.now += 0.12
        self.assertEqual(ctrl.poll_once(), wg.DRAG_POLL_S)
        self.assertEqual(len(hypr.batches), 0)

        # Release drag (stationary for >= 180 ms total) -> hides overlay, saves pre-snap state, executes batch snap
        self.now += 0.08
        self.assertEqual(ctrl.poll_once(), wg.IDLE_POLL_S)
        self.assertEqual(overlay.events[-1], ("hide",))
        self.assertEqual(len(hypr.batches), 1)
        snap_cmds = hypr.batches[0]
        self.assertIn("dispatch resizewindowpixel exact 948 984,address:0xwin", snap_cmds)
        self.assertIn("dispatch movewindowpixel exact 8 40,address:0xwin", snap_cmds)
        self.assertIn("dispatch alterzorder top,address:0xwin", snap_cmds)

        snap_st = wg.load_snap_state(self.snap_file)
        self.assertEqual(snap_st["0xwin"]["zone"], "left")
        self.assertEqual(snap_st["0xwin"]["prev_at"], [400, 200])
        self.assertEqual(snap_st["0xwin"]["prev_size"], [1100, 720])
        self.assertEqual(snap_st["0xwin"]["snapped_rect"], [8, 40, 948, 984])

        # Slight release twitch within 0.45s post-snap grace period must NOT auto-unsnap
        hypr.active["at"] = [60, 60]
        hypr.active["size"] = [948, 984]
        self.now += 0.20
        ctrl.poll_once()
        self.assertEqual(len(hypr.batches), 1)
        self.assertIn("0xwin", wg.load_snap_state(self.snap_file))

        # Now simulate Hyprland settled at snapped geometry and grace period elapsed (> 0.45s)
        hypr.active["at"] = [8, 40]
        hypr.active["size"] = [948, 984]
        self.now += 0.30
        ctrl.poll_once()

        # User drags > 25px away from snapped position -> restores pre-snap size (1100x720) centered under cursor
        self.now += 0.03
        hypr.active["at"] = [120, 90]
        hypr.cursor = {"x": 700, "y": 110}
        ctrl.poll_once()

        self.assertEqual(len(hypr.batches), 2)
        unsnap_cmds = hypr.batches[1]
        self.assertIn("dispatch resizewindowpixel exact 1100 720,address:0xwin", unsnap_cmds)
        # Centered horizontally under cursor x=700 -> 700 - 1100/2 = 150
        self.assertTrue(any("dispatch movewindowpixel exact 150 " in c for c in unsnap_cmds))
        self.assertNotIn("0xwin", wg.load_snap_state(self.snap_file))

    def test_cursor_move_while_window_stationary_finishes_drag_immediately(self):
        win = {
            "address": "0xwin2",
            "title": "Browser",
            "class": "ladybird",
            "monitor": 0,
            "workspace": {"id": 1, "name": "1"},
            "floating": True,
            "fullscreen": 0,
            "at": [300, 150],
            "size": [1200, 760],
        }
        hypr = FakeHypr(active=win, cursor={"x": 900, "y": 200}, clients=[win])
        overlay = FakeOverlay()
        ctrl = wg.GestureController(
            hypr,
            overlay=overlay,
            notify_fn=lambda *a: None,
            config_file=self.cfg_file,
            snap_state_file=self.snap_file,
            shake_state_file=self.shake_file,
            layout_conf_file=self.layout_file,
            is_locked_fn=lambda: False,
            clock_fn=self._clock,
        )

        # Register floating window
        ctrl.poll_once()

        # Drag wide window center past right edge -> triggers Right Half via win_rect
        self.now += 0.03
        hypr.active["at"] = [740, 150]
        hypr.cursor = {"x": 1340, "y": 400}
        self.assertEqual(ctrl.poll_once(), wg.DRAG_POLL_S)
        self.assertEqual(overlay.events[-1][5], "Right Half")

        # Tiny 2px cursor jitter while window stays still does NOT prematurely release
        self.now += 0.03
        hypr.cursor = {"x": 1342, "y": 400}
        self.assertEqual(ctrl.poll_once(), wg.DRAG_POLL_S)
        self.assertEqual(len(hypr.batches), 0)

        # Cursor moves >= 3px from last drag cursor while window stays still -> instant snap!
        self.now += 0.03
        hypr.cursor = {"x": 1344, "y": 400}
        self.assertEqual(ctrl.poll_once(), wg.IDLE_POLL_S)
        self.assertEqual(len(hypr.batches), 1)
        self.assertEqual(wg.load_snap_state(self.snap_file)["0xwin2"]["zone"], "right")

    def test_lock_screen_suppresses_gestures_and_hides_overlay(self):
        locked = [False]
        win = {"address": "0x1", "monitor": 0, "workspace": {"id": 1}, "floating": True, "fullscreen": 0,
               "at": [400, 200], "size": [800, 600]}
        hypr = FakeHypr(active=win, cursor={"x": 5, "y": 500})
        overlay = FakeOverlay()
        ctrl = wg.GestureController(
            hypr,
            overlay=overlay,
            config_file=self.cfg_file,
            snap_state_file=self.snap_file,
            shake_state_file=self.shake_file,
            is_locked_fn=lambda: locked[0],
            clock_fn=self._clock,
        )
        ctrl.poll_once()
        self.now += 0.03
        hypr.active["at"] = [10, 200]
        ctrl.poll_once()
        self.assertEqual(overlay.events[-1][0], "show")

        locked[0] = True
        self.now += 0.03
        self.assertEqual(ctrl.poll_once(), wg.LOCKED_POLL_S)
        self.assertEqual(overlay.events[-1], ("hide",))


class ConfigAndUnixSocketTests(unittest.TestCase):
    def setUp(self):
        self.tmp = pathlib.Path(tempfile.mkdtemp(prefix="obuntu-gestures-cfg-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.old_env = {k: os.environ.get(k) for k in ("HOME", "XDG_CONFIG_HOME", "XDG_RUNTIME_DIR")}
        os.environ["HOME"] = str(self.tmp)
        os.environ["XDG_CONFIG_HOME"] = str(self.tmp / "config")
        os.environ["XDG_RUNTIME_DIR"] = str(self.tmp / "run")
        (self.tmp / "run").mkdir(parents=True, exist_ok=True)
        self.addCleanup(self._restore_env)

    def _restore_env(self):
        for k, v in self.old_env.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v

    def test_config_load_save_and_corrupt_json_recovery(self):
        p = self.tmp / "config/obuntu/window-gestures.json"
        # Missing file returns defaults
        self.assertEqual(wg.load_config(p), wg.DEFAULT_CONFIG)

        # Save & reload
        saved = wg.set_config_value("edge_snap", "false", p)
        self.assertFalse(saved["edge_snap"])
        saved = wg.set_config_value("snap_threshold_px", "24", p)
        self.assertEqual(saved["snap_threshold_px"], 24)
        self.assertEqual(wg.load_config(p)["snap_threshold_px"], 24)

        with self.assertRaises(ValueError):
            wg.set_config_value("unknown_key", "true", p)
        with self.assertRaises(ValueError):
            wg.set_config_value("edge_snap", "maybe", p)

        # Corrupt JSON recovers cleanly to defaults
        p.write_text("{not valid json!!!", encoding="utf-8")
        self.assertEqual(wg.load_config(p), wg.DEFAULT_CONFIG)

        # Non-dict JSON recovers cleanly
        p.write_text("[1, 2, 3]", encoding="utf-8")
        self.assertEqual(wg.load_config(p), wg.DEFAULT_CONFIG)

    def test_hypr_unix_socket_direct_query_and_batch(self):
        sock_file = str(self.tmp / "run" / "fake.sock")
        received: list[str] = []
        srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        srv.bind(sock_file)
        srv.listen(4)
        self.addCleanup(srv.close)

        def _serve():
            for _ in range(2):
                conn, _ = srv.accept()
                with conn:
                    req = conn.recv(4096).decode("utf-8")
                    received.append(req)
                    if req == "j/cursorpos":
                        conn.sendall(b'{"x": 42, "y": 99}')
                    else:
                        conn.sendall(b"ok")

        t = threading.Thread(target=_serve, daemon=True)
        t.start()

        hypr = wg.HyprSocket(cmd_sock_path=sock_file)
        self.assertEqual(hypr.query("cursorpos"), {"x": 42, "y": 99})
        self.assertEqual(hypr.batch(["dispatch movewindowpixel exact 10 20,address:0x1", "dispatch alterzorder top,address:0x1"]), "ok")
        t.join(timeout=2.0)

        self.assertEqual(received[0], "j/cursorpos")
        self.assertEqual(
            received[1],
            "[[BATCH]]dispatch movewindowpixel exact 10 20,address:0x1 ; dispatch alterzorder top,address:0x1",
        )

    def test_obuntu_window_cli_gestures_shake_and_snap_restore(self):
        w = load_obuntu_window()
        calls: list[tuple] = []
        mons = [{"id": 0, "focused": True, "x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "reserved": [0, 32, 0, 48]}]
        win = {
            "address": "0xabc",
            "title": "Terminal",
            "class": "foot",
            "monitor": 0,
            "workspace": {"id": 1, "name": "1"},
            "floating": True,
            "fullscreen": False,
            "grouped": [],
            "at": [350, 180],
            "size": [1000, 680],
        }
        other = {
            "address": "0xdef",
            "title": "Docs",
            "class": "firefox",
            "monitor": 0,
            "workspace": {"id": 1, "name": "1"},
            "floating": True,
            "fullscreen": False,
            "pinned": False,
            "mapped": True,
        }
        w.hj = lambda what: win if what == "activewindow" else (mons if what == "monitors" else [win, other])
        w.disp = lambda *a: calls.append(a)

        # gestures status --json & gestures set
        buf = io.StringIO()
        with redirect_stdout(buf):
            self.assertEqual(w.main(["gestures", "status", "--json"]), 0)
        st = json.loads(buf.getvalue())
        self.assertFalse(st["running"])
        self.assertTrue(st["config"]["edge_snap"])

        buf = io.StringIO()
        with redirect_stdout(buf):
            self.assertEqual(w.main(["gestures", "set", "corner_band_px", "160", "--json"]), 0)
        self.assertEqual(json.loads(buf.getvalue())["config"]["corner_band_px"], 160)

        # snap top-left saves pre-snap geometry, then snap restore brings back 1000x680 @ (350, 180)
        self.assertEqual(w.main(["snap", "top-left"]), 0)
        self.assertIn("0xabc", wg.load_snap_state())
        calls.clear()
        self.assertEqual(w.main(["snap", "restore"]), 0)
        self.assertIn(("resizewindowpixel", "exact 1000 680,address:0xabc"), calls)
        self.assertIn(("movewindowpixel", "exact 350 180,address:0xabc"), calls)
        self.assertNotIn("0xabc", wg.load_snap_state())

        # snap restore with no saved state falls back to center
        calls.clear()
        self.assertEqual(w.main(["snap", "restore"]), 0)
        cx, cy, cw, ch = wl.compute_snap_rect((0, 32, 1920, 1000), "center")
        self.assertIn(("resizewindowpixel", f"exact {cw} {ch},address:0xabc"), calls)
        self.assertIn(("movewindowpixel", f"exact {cx} {cy},address:0xabc"), calls)

        # shake CLI minimizes other window
        calls.clear()
        buf = io.StringIO()
        with redirect_stdout(buf):
            self.assertEqual(w.main(["shake", "--quiet", "--json"]), 0)
        res = json.loads(buf.getvalue())
        self.assertEqual(res["action"], "minimized")
        self.assertIn(("movetoworkspacesilent", "special:minimized,address:0xdef"), calls)

    def test_obuntu_window_maximize_floating_tiled_and_fullscreen1(self):
        w = load_obuntu_window()
        calls: list[tuple] = []
        mons = [{"id": 0, "focused": True, "x": 0, "y": 0, "width": 1920, "height": 1080, "scale": 1.0, "reserved": [0, 32, 0, 48]}]
        win = {
            "address": "0xf1",
            "title": "Ladybird",
            "class": "ladybird",
            "monitor": 0,
            "workspace": {"id": 1, "name": "1"},
            "floating": True,
            "fullscreen": 0,
            "grouped": [],
            "at": [350, 180],
            "size": [1000, 680],
        }
        w.hj = lambda what: win if what == "activewindow" else (mons if what == "monitors" else [win])
        w.disp = lambda *a: calls.append(a)

        # 1. Floating normal window -> snaps to full usable work-area (no fullscreen 1!)
        self.assertEqual(w.main(["maximize"]), 0)
        mx, my, mw, mh = wl.compute_snap_rect((0, 32, 1920, 1000), "maximize")
        self.assertIn(("resizewindowpixel", f"exact {mw} {mh},address:0xf1"), calls)
        self.assertIn(("movewindowpixel", f"exact {mx} {my},address:0xf1"), calls)
        self.assertNotIn(("fullscreen", "1"), calls)
        self.assertEqual(wg.load_snap_state()["0xf1"]["zone"], "maximize")

        # 2. Floating maximised window (within 24px tolerance) -> alias `maximise` restores pre-maximise geometry
        win["at"] = [mx + 4, my + 2]
        win["size"] = [mw - 6, mh - 4]
        calls.clear()
        self.assertEqual(w.main(["maximise"]), 0)
        self.assertIn(("resizewindowpixel", "exact 1000 680,address:0xf1"), calls)
        self.assertIn(("movewindowpixel", "exact 350 180,address:0xf1"), calls)
        self.assertNotIn("0xf1", wg.load_snap_state())

        # 3. Window currently stuck in Hyprland fullscreen == 1 -> toggles out of fullscreen 1 first
        win["fullscreen"] = 1
        calls.clear()
        self.assertEqual(w.main(["maximize"]), 0)
        self.assertEqual(calls, [("fullscreen", "1")])

        # 4. Tiled window -> keeps native Hyprland fullscreen 1
        win["floating"] = False
        win["fullscreen"] = 0
        calls.clear()
        self.assertEqual(w.main(["maximize"]), 0)
        self.assertEqual(calls, [("fullscreen", "1")])

    def test_gestures_cmd_systemd_start_stop_and_fallback(self):
        w = load_obuntu_window()
        sc_calls: list[tuple[str, ...]] = []
        popen_calls: list[list[str]] = []

        class _Res:
            def __init__(self, rc: int):
                self.returncode = rc

        w._can_use_systemd_user = lambda: True
        w._systemctl_user = lambda *a: (sc_calls.append(a), _Res(0))[1]
        orig_popen = w.subprocess.Popen
        try:
            w.subprocess.Popen = lambda argv, **kw: popen_calls.append(list(argv))
            # Start succeeds via systemd --user (no detached fallback Popen)
            self.assertEqual(w.main(["gestures", "start"]), 0)
            self.assertEqual(sc_calls, [("start", "obuntu-window-gestures.service")])
            self.assertEqual(popen_calls, [])

            # Stop stops active systemd --user unit cleanly
            sc_calls.clear()
            self.assertEqual(w.main(["gestures", "stop"]), 0)
            self.assertIn(("is-active", "--quiet", "obuntu-window-gestures.service"), sc_calls)
            self.assertIn(("stop", "obuntu-window-gestures.service"), sc_calls)

            # Fallback to detached Popen when systemd start fails
            sc_calls.clear()
            w._systemctl_user = lambda *a: (sc_calls.append(a), _Res(1))[1]
            self.assertEqual(w.main(["gestures", "start"]), 0)
            self.assertEqual(len(popen_calls), 1)
            self.assertIn("desktop.window_gestures", popen_calls[0])
        finally:
            w.subprocess.Popen = orig_popen

    def test_hyprland_autostart_and_quickshell_wiring(self):
        hypr_conf = (SHARE / "hypr/hyprland.conf").read_text(encoding="utf-8")
        self.assertIn(
            "exec-once = systemctl --user start obuntu-window-gestures.service || obuntu-window gestures start",
            hypr_conf,
        )

        bindings_conf = (SHARE / "hypr/bindings.conf").read_text(encoding="utf-8")
        self.assertIn("bind = $mod ALT, F, exec, obuntu-window maximize", bindings_conf)

        svc_path = ROOT / "overlay/etc/systemd/user/obuntu-window-gestures.service"
        self.assertTrue(svc_path.is_file(), "expected obuntu-window-gestures.service unit file")
        svc_txt = svc_path.read_text(encoding="utf-8")
        for expected in (
            "PartOf=graphical-session.target",
            "After=graphical-session.target",
            "Type=simple",
            "ExecStart=/usr/local/bin/obuntu-window gestures start --foreground",
            "Restart=on-failure",
            "RestartSec=2",
            "MemoryMax=48M",
            "CPUQuota=10%",
            "WantedBy=graphical-session.target",
        ):
            self.assertIn(expected, svc_txt)

        shell_qml = (SHARE / "quickshell/shell.qml").read_text(encoding="utf-8") + (SHARE / "quickshell/Late.qml").read_text(encoding="utf-8")
        self.assertIn("SnapOverlay", shell_qml)
        self.assertIn('target: "snapPreview"', shell_qml)

        snap_qml = (SHARE / "quickshell/overlays/SnapOverlay.qml").read_text(encoding="utf-8")
        self.assertIn('WlrLayershell.namespace: "obuntu-snap-preview"', snap_qml)
        self.assertIn("WlrKeyboardFocus.None", snap_qml)
        self.assertIn("mask: Region {}", snap_qml)
        self.assertIn("interval: 4000", snap_qml)

        # Ensure SnapOverlayClient passes `--` before target/function so CLI11 never
        # misparses `show` as the built-in subcommand or negative monitor X coordinates as flags.
        ran: list[list[str]] = []
        client = wg.SnapOverlayClient()
        orig_which = wg.shutil.which
        orig_run = wg.subprocess.run
        try:
            wg.shutil.which = lambda name: "/usr/bin/qs" if name == "qs" else orig_which(name)
            wg.subprocess.run = lambda argv, **kw: ran.append(list(argv))
            client._exec_ipc(["show", "-1912", "40", "948", "984", "Left Half"])
        finally:
            wg.shutil.which = orig_which
            wg.subprocess.run = orig_run
        self.assertEqual(
            ran,
            [["qs", "-p", wg.SHELL_QML, "ipc", "call", "--", "snapPreview", "show", "-1912", "40", "948", "984", "Left Half"]],
        )

    def test_controller_preview_covers_full_slot_while_drop_insets_for_hyprbars(self):
        # Configure active small (22px) hyprbars titlebars in temp XDG_CONFIG_HOME
        tb_dir = self.tmp / "config/obuntu"
        tb_dir.mkdir(parents=True, exist_ok=True)
        (tb_dir / "titlebars.json").write_text(
            json.dumps({"enabled": True, "mode": "floating", "size": "small"}),
            encoding="utf-8",
        )
        layout_p = tb_dir / "window-layout.conf"
        wl.write_layout_conf("freedom", layout_p)

        mons = [{
            "id": 0, "focused": True, "x": 0, "y": 0, "width": 1920, "height": 1200,
            "scale": 1.0, "reserved": [0, 24, 0, 48],
        }]
        state = {
            "at": [400, 200],
            "size": [1000, 680],
            "cursor": {"x": 900, "y": 210},
        }
        batches: list[list[str]] = []
        shown: list[tuple[int, int, int, int, str]] = []

        class _FakeHypr:
            def query(self, cmd: str):
                if cmd == "monitors":
                    return mons
                if cmd == "cursorpos":
                    return state["cursor"]
                if cmd == "activewindow":
                    return {
                        "address": "0xaa",
                        "class": "com.mitchellh.ghostty",
                        "monitor": 0,
                        "workspace": {"id": 1},
                        "floating": True,
                        "fullscreen": 0,
                        "fullscreenClient": 0,
                        "grouped": [],
                        "at": list(state["at"]),
                        "size": list(state["size"]),
                    }
                return None

            def batch(self, cmds: list[str]):
                batches.append(list(cmds))
                return "ok"

        class _FakeOverlay:
            def show(self, x, y, w, h, label):
                shown.append((x, y, w, h, label))

            def hide(self):
                pass

        now = [100.0]
        ctrl = wg.GestureController(
            _FakeHypr(),
            overlay=_FakeOverlay(),
            notify_fn=None,
            config_file=tb_dir / "window-gestures.json",
            snap_state_file=self.tmp / "run/snap.json",
            shake_state_file=self.tmp / "run/shake.json",
            layout_conf_file=layout_p,
            is_locked_fn=lambda: False,
            clock_fn=lambda: now[0],
        )

        # Initial poll registers active window
        ctrl.poll_once()
        # Drag toward left edge
        now[0] = 100.05
        state["at"] = [10, 120]
        state["cursor"] = {"x": 8, "y": 300}
        ctrl.poll_once()

        # Overlay preview occupies the FULL visual outer frame (y=32, h=1112)
        self.assertEqual(shown[-1], (8, 32, 948, 1112, "Left Half"))

        # Drop settles -> client placed at y=54, h=1090 so 22px hyprbars sits at y=32..54 below TopBar!
        now[0] = 100.30
        ctrl.poll_once()
        self.assertTrue(batches, "expected snap batch on drop")
        self.assertIn("dispatch resizewindowpixel exact 948 1090,address:0xaa", batches[-1])
        self.assertIn("dispatch movewindowpixel exact 8 54,address:0xaa", batches[-1])

    def test_migration_script_exists_and_updates_user_config_safely(self):
        mig = SHARE / "migrations/20261218170000-freedom-snap-and-maximize.sh"
        self.assertTrue(mig.is_file())
        self.assertTrue(os.access(mig, os.X_OK), "migration script must be executable")
        txt = mig.read_text(encoding="utf-8")
        self.assertIn("obuntu-titlebars write", txt)
        self.assertIn("obuntu-window-gestures.service", txt)
        self.assertIn("obuntu-idle-lock start", txt)



class FocusedWindowIsInFrontTests(unittest.TestCase):
    """The window you type in is the one you see, however it got the focus."""

    def focus(self, event="activewindowv2>>aa", follow_mouse=2, times=1, **win):
        fake = FakeHypr(active={"address": "0xaa", "class": "app", "floating": True, "fullscreen": 0, "at": [0, 0], "size": [900, 600], **win})
        plain = fake.query
        self.asked = []
        fake.query = lambda cmd: (self.asked.append(cmd), {"int": follow_mouse})[1] if cmd.startswith("getoption") else plain(cmd)
        ctrl = wg.GestureController(hypr=fake, overlay=FakeOverlay())
        for _ in range(times):
            ctrl.handle_hypr_event(event)
        return [d for d in fake.dispatches if d[0] == "alterzorder"]

    def test_a_floating_window_that_gets_the_focus_is_raised(self):
        self.assertEqual(self.focus(), [("alterzorder", "top,address:0xaa")])

    def test_tiled_and_full_screen_windows_are_left_alone(self):
        self.assertEqual(self.focus(floating=False), [])
        self.assertEqual(self.focus(fullscreen=2), [])

    def test_only_for_the_window_the_event_is_about(self):
        self.assertEqual(self.focus("activewindowv2>>bb"), [])
        self.assertEqual(self.focus("fullscreen>>1"), [])

    def test_never_when_the_focus_follows_the_mouse_and_asked_once(self):
        self.assertEqual(self.focus(follow_mouse=1, times=3), [])
        self.assertEqual(len(self.asked), 1)


if __name__ == "__main__":
    unittest.main()
