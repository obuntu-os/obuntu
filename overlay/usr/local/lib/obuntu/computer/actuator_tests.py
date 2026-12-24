"""The pointer must be noticed by the window under it (hover), and must end exactly where it was sent."""
from __future__ import annotations

import pathlib
import sys
import unittest
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
from computer import actuator as A  # noqa: E402

RECTS = [(0, 0, 1535, 959), (1536, 0, 3455, 1079)]


class FakePointer:
    moves: list[tuple[float, float]] = []
    up = True

    def __enter__(self): return self
    def __exit__(self, *_a): return None
    def connect(self): return self.up
    def motion(self, dx, dy): self.moves.append((dx, dy))
    def roundtrip(self): return None


class HoverTests(unittest.TestCase):
    def setUp(self):
        FakePointer.moves, FakePointer.up = [], True
        for p in (mock.patch.object(A, "WaylandVirtualPointer", FakePointer), mock.patch.object(A, "cursor_pos", lambda: None),
                  mock.patch.object(A, "hypr_dispatch", lambda *_a, **_k: (True, "ok")), mock.patch.object(A.time, "sleep", lambda _s: None)):
            p.start()
            self.addCleanup(p.stop)

    def move(self, x):
        return A.WaylandActuator().move_cursor(x, 300, smooth=False, mon_rects=RECTS)[0]

    def test_the_window_below_gets_a_real_motion_and_the_pointer_ends_in_place(self):
        self.assertTrue(self.move(700))
        self.assertEqual(FakePointer.moves, [(-1, 0), (1, 0)])

    def test_it_does_not_push_against_a_left_edge(self):
        for x in (0, 1536):
            FakePointer.moves = []
            self.move(x)
            self.assertEqual(FakePointer.moves, [(1, 0), (-1, 0)], x)

    def test_without_a_virtual_pointer_the_move_still_works(self):
        FakePointer.up = False
        self.assertTrue(self.move(700))
        self.assertEqual(FakePointer.moves, [])

    def test_a_dry_run_touches_nothing(self):
        self.assertTrue(A.WaylandActuator(dry_run=True).hover(10, 10)[0])
        self.assertEqual(FakePointer.moves, [])


class PointerClockTests(unittest.TestCase):
    def test_two_connections_share_the_systems_clock(self):
        """Every click opens a new virtual pointer. Its events must carry real time: with a clock that restarted per
        connection, GTK menus ignored each click as part of the one that opened them."""
        from computer import wl_pointer as W
        with mock.patch.object(W.time, "monotonic", lambda: 5000.0):
            first = W.WaylandVirtualPointer()._now_ms()
        with mock.patch.object(W.time, "monotonic", lambda: 5001.5):
            second = W.WaylandVirtualPointer()._now_ms()
        self.assertEqual((first, second - first), (5_000_000, 1500))


class PointerScrollTests(unittest.TestCase):
    def test_a_wheel_scroll_never_sends_axis_stop(self):
        """In one frame with the scroll, axis_stop cancels it in Chromium browsers (nothing moved)."""
        import struct
        from computer import wl_pointer as W
        vp, sent = W.WaylandVirtualPointer(), []
        vp._vp_id = 9
        with mock.patch.object(vp, "_send", sent.append), mock.patch.object(vp, "roundtrip"):
            vp.scroll(dy_steps=5, dx_steps=-2)
        data, ops = b"".join(sent), []
        while data:
            _obj, head = struct.unpack("=II", data[:8])
            ops.append(head & 0xFFFF)
            data = data[head >> 16:]
        self.assertEqual(ops, [W.ZWLR_VP_AXIS_SOURCE, W.ZWLR_VP_AXIS_DISCRETE, W.ZWLR_VP_AXIS_DISCRETE, W.ZWLR_VP_FRAME])


if __name__ == "__main__":
    unittest.main()
