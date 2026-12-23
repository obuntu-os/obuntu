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


if __name__ == "__main__":
    unittest.main()
