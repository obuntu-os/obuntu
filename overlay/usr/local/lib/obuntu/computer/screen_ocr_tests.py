#!/usr/bin/env python3
"""Tests for computer/screen_ocr.py (no real model: decode and crop geometry on tiny fixtures)."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import os
import pathlib
import sys
import tempfile
import unittest
import unittest.mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from computer import screen_ocr as so  # noqa: E402

try:
    import numpy as np
    from PIL import Image
    HAVE = True
except Exception:  # noqa: BLE001
    HAVE = False

CHARSET = "abc "


def onehot(seq, n=5):
    lg = np.full((len(seq), n), -5.0, np.float32)
    for t, i in enumerate(seq):
        lg[t, i] = 5.0
    return lg


@unittest.skipUnless(HAVE, "numpy/Pillow not installed")
class DecodeTests(unittest.TestCase):
    def test_ctc_collapses_repeats_and_blanks(self):
        # blank=0, a=1, b=2: a a _ a b b _ -> "aab"
        text, conf = so.ctc_decode(onehot([1, 1, 0, 1, 2, 2, 0]), CHARSET)
        self.assertEqual(text, "aab")
        self.assertGreater(conf, 0.9)

    def test_ctc_all_blank_is_empty_with_zero_confidence(self):
        self.assertEqual(so.ctc_decode(onehot([0, 0, 0]), CHARSET), ("", 0.0))

    def test_ctc_strips_and_ignores_unknown_classes(self):
        self.assertEqual(so.ctc_decode(onehot([4, 0, 1, 0, 2, 4, 0], 9), CHARSET)[0], "ab")   # ' a b ' trimmed; class 8 unused
        self.assertEqual(so.ctc_decode(onehot([8, 0, 1], 9), CHARSET)[0], "a")                 # class 8 is outside the charset

    def test_crop_box_height_aspect_and_cap(self):
        img = Image.new("RGB", (400, 200), (255, 255, 255))
        a = so.crop_box(img, (100, 50, 164, 66), 32)          # 64x16 + 2px context each side -> 68x20 -> 32 high
        self.assertEqual(a.shape[0], 32)
        self.assertEqual(a.shape[1], round(68 * 32 / 20))
        wide = so.crop_box(Image.new("RGB", (2000, 40), 0), (0, 5, 1900, 25), 32)
        self.assertEqual(wide.shape, (32, so.MAX_WIDTH))
        self.assertIsNone(so.crop_box(img, (10, 10, 12, 11), 32))
        self.assertEqual(so.crop_box(img, (-30, -30, 20, 20), 32).shape[0], 32)  # clamped to the image

    def test_one_line(self):
        self.assertTrue(so.one_line(80, 20))
        self.assertFalse(so.one_line(20, 80))     # tall
        self.assertFalse(so.one_line(30, 28))     # near-square: an icon
        self.assertFalse(so.one_line(60, 5))      # too thin to read


class ModelLookupTests(unittest.TestCase):
    def test_missing_model_is_off(self):
        with tempfile.TemporaryDirectory() as d, unittest.mock.patch.dict(os.environ, {"HOME": d, "OBUNTU_SCREEN_OCR": ""}):
            so._shared, so._failed = None, ""
            self.assertIsNone(so.find_model())
            self.assertIsNone(so.shared())
            st = so.status()
            self.assertFalse(st["ready"])
            self.assertIn("not installed", st["hint"] if not st["model"] else "not installed")
            so._shared, so._failed = None, ""

    def test_off_switch(self):
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_SCREEN_OCR": "off"}):
            self.assertTrue(so.disabled())
            self.assertIsNone(so.shared())


if __name__ == "__main__":
    unittest.main()
