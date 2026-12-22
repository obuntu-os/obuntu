#!/usr/bin/env python3
"""Tests for computer/screen_det.py (no screen, no real model needed; decode tests need numpy)."""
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

from computer import Rect, UIElement  # noqa: E402
from computer import screen_det as sd  # noqa: E402

try:
    import numpy as np  # noqa: F401
    HAVE_NP = True
except Exception:  # noqa: BLE001
    HAVE_NP = False

CLASSES = sd.DEFAULT_META["classes"]


def ocr(name, x, y, w=40, h=14):
    return UIElement(id="t1", role="text", name=name, rect=Rect(x, y, w, h), source="ocr")


class PureTests(unittest.TestCase):
    def test_to_elements_scales_names_and_filters(self):
        origin = Rect(100, 50, 2000, 1000)
        # model input 1024 for a 2000 px wide window -> scale 0.512
        dets = [
            (100, 100, 200, 130, CLASSES.index("button"), 0.9),   # button with "Save" inside
            (300, 100, 330, 130, CLASSES.index("icon"), 0.8),     # unnamed icon: kept, clickable
            (400, 400, 500, 420, CLASSES.index("text"), 0.7),     # unnamed text: dropped (noise)
            (0, 0, 1024, 512, CLASSES.index("other"), 0.6),       # whole-window box: dropped
        ]
        scale = 1024 / 2000
        save = ocr("Save", 100 + int(120 / scale), 50 + int(105 / scale))
        els = sd.to_elements(dets, scale=scale, origin=origin, classes=CLASSES, text_els=[save])
        self.assertEqual([e.role for e in els], ["push button", "icon"])
        b = els[0]
        self.assertEqual(b.name, "Save")
        self.assertEqual(b.source, "detector")
        self.assertTrue(b.clickable)
        self.assertEqual((b.rect.x, b.rect.y), (100 + int(100 / scale), 50 + int(100 / scale)))
        self.assertEqual(els[1].name, "(icon)")
        self.assertEqual([e.id for e in els], ["d1", "d2"])

    def test_existing_accessible_element_wins(self):
        origin = Rect(0, 0, 1024, 768)
        a11y = UIElement(id="a1", role="push button", name="OK", rect=Rect(100, 100, 100, 30), source="atspi")
        els = sd.to_elements([(100, 100, 200, 130, 0, 0.9)], scale=1.0, origin=origin, classes=CLASSES,
                             existing=[a11y])
        self.assertEqual(els, [])

    def test_text_field_is_editable(self):
        els = sd.to_elements([(10, 10, 300, 40, CLASSES.index("text_field"), 0.9)], scale=1.0,
                             origin=Rect(0, 0, 1024, 768), classes=CLASSES)
        self.assertTrue(els[0].editable)
        self.assertEqual(els[0].role, "entry")

    def test_reader_names_unnamed_boxes(self):
        origin = Rect(0, 0, 1000, 600)
        seen = []

        def reader(x1, y1, x2, y2):
            seen.append((x1, y1, x2, y2))
            return "Cancel"
        dets = [
            (10, 10, 110, 40, CLASSES.index("button"), 0.9),     # unnamed button: read
            (200, 10, 232, 42, CLASSES.index("icon"), 0.9),      # icon: never read
            (300, 10, 380, 40, CLASSES.index("text"), 0.8),      # unnamed text: now kept, named by the reader
            (500, 10, 520, 90, CLASSES.index("button"), 0.8),    # tall sliver: not a text line, not read
        ]
        els = sd.to_elements(dets, scale=1.0, origin=origin, classes=CLASSES, reader=reader)
        self.assertEqual(seen, [(10, 10, 110, 40), (300, 10, 380, 40)])
        self.assertEqual([(e.role, e.name) for e in els],
                         [("push button", "Cancel"), ("icon", "(icon)"), ("label", "Cancel"), ("push button", "(button)")])

    def test_ocr_words_win_over_the_reader(self):
        save = ocr("Save", 20, 15)
        els = sd.to_elements([(10, 10, 110, 40, 0, 0.9)], scale=1.0, origin=Rect(0, 0, 1000, 600), classes=CLASSES,
                             text_els=[save], reader=lambda *a: self.fail("reader must not run when OCR already named it"))
        self.assertEqual(els[0].name, "Save")

    def test_reader_budget(self):
        calls = []
        dets = [(10, 10 + 40 * i, 110, 40 + 40 * i, 0, 0.9) for i in range(sd.MAX_DETECTIONS)]
        sd.to_elements(dets, scale=1.0, origin=Rect(0, 0, 4000, 4000), classes=CLASSES,
                       reader=lambda *a: calls.append(a) or "x")
        self.assertLessEqual(len(calls), sd.MAX_READS)

    def test_boxes_read_side_by_side_give_the_same_elements(self):
        from concurrent.futures import ThreadPoolExecutor
        import time
        dets = [(10.0 * i, 0.0, 10.0 * i + 60, 20.0, 7 if i % 3 else 0, 0.9 - i / 100) for i in range(60)]

        def run(read_map, limit):
            seen = []

            def reader(x1, *_):
                seen.append(x1)
                time.sleep(0.001 * (int(x1) % 7))         # finish out of order
                return "" if int(x1) % 40 == 0 else f"w{x1}"
            els = sd.to_elements(dets, scale=1.0, origin=Rect(0, 0, 2000, 1000), classes=sd.DEFAULT_META["classes"],
                                 reader=reader, limit=limit, read_map=read_map)
            return [(e.id, e.name, e.role, e.rect.x) for e in els], sorted(seen)

        with ThreadPoolExecutor(4) as pool:
            for limit in (5, 40):
                self.assertEqual(run(map, limit), run(pool.map, limit))
        self.assertLessEqual(len(run(map, 5)[1]), 7)          # stops reading once enough elements are found

    def test_merge_drops_ocr_words_taken_by_a_detection(self):
        save = ocr("Save", 120, 105)
        other = ocr("Untitled document", 400, 300, 120)
        d = UIElement(id="d1", role="push button", name="Save", rect=Rect(100, 100, 100, 30), source="detector")
        dets, rest = sd.merge_with_ocr([d], [save, other])
        self.assertEqual(rest, [other])

    def test_nms(self):
        a = (0, 0, 100, 30, 0, 0.9)
        b = (2, 1, 101, 31, 6, 0.5)    # near-duplicate, lower score
        c = (300, 0, 400, 30, 0, 0.7)
        self.assertEqual(sd.nms([b, a, c]), [a, c])


@unittest.skipUnless(HAVE_NP, "numpy not installed")
class DecodeTests(unittest.TestCase):
    @staticmethod
    def full_scan(heat, size, off, stride, thresh, k=300):
        """The plain version: 3x3 max-pool over the whole heatmap, then the k best."""
        hm = 1.0 / (1.0 + np.exp(-heat))
        C, H, W = hm.shape
        pad = np.pad(hm, ((0, 0), (1, 1), (1, 1)), constant_values=-1.0)
        win = np.max(np.stack([pad[:, dy:dy + H, dx:dx + W] for dy in range(3) for dx in range(3)]), axis=0)
        out = []
        for c, y, x in zip(*np.nonzero((hm == win) & (hm > thresh))):
            w, h = float(np.exp(size[0, y, x]) * stride), float(np.exp(size[1, y, x]) * stride)
            cx, cy = (x + float(off[0, y, x])) * stride, (y + float(off[1, y, x])) * stride
            out.append((cx - w / 2, cy - h / 2, cx + w / 2, cy + h / 2, int(c), float(hm[c, y, x])))
        return sorted(out, key=lambda t: -t[5])[:k]

    def test_same_boxes_as_a_full_scan(self):
        rng = np.random.default_rng(0)
        for n, shape in enumerate([(10, 36, 64), (3, 8, 8), (1, 1, 1), (10, 40, 40)]):
            heat = (rng.normal(-3, 2.5, shape)).astype(np.float32)
            heat[0, 0, 0] = 4.0                                # a peak in the corner
            size, off = rng.normal(1, 0.5, (2, *shape[1:])).astype(np.float32), rng.random((2, *shape[1:])).astype(np.float32)
            for thresh in (0.34, 0.9):
                self.assertEqual(sd.decode(heat, size, off, stride=4, thresh=thresh), self.full_scan(heat, size, off, 4, thresh), (n, thresh))

    def test_nothing_above_the_threshold(self):
        z = np.zeros((2, 8, 8), np.float32)
        self.assertEqual(sd.decode(np.full((10, 8, 8), -9, np.float32), z, z, stride=4, thresh=0.34), [])


class FallbackTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.img = pathlib.Path(self.tmp.name) / "shot.png"
        self.img.write_bytes(b"\x89PNG\r\n\x1a\nnot-really")
        sd._shared, sd._failed = None, ""

    def tearDown(self):
        sd._shared, sd._failed = None, ""
        self.tmp.cleanup()

    def test_off_switch(self):
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_SCREEN_DET": "off"}):
            self.assertTrue(sd.disabled())
            self.assertEqual(sd.detect_elements(str(self.img), Rect(0, 0, 10, 10)), [])
            self.assertFalse(sd.status()["ready"])

    def test_missing_model_is_harmless(self):
        with unittest.mock.patch.object(sd, "model_paths", lambda: [pathlib.Path(self.tmp.name) / "none.onnx"]):
            self.assertEqual(sd.detect_elements(str(self.img), Rect(0, 0, 10, 10)), [])
            self.assertIn("not installed", sd.status()["hint"])

    def test_broken_model_or_missing_runtime_is_harmless(self):
        bad = pathlib.Path(self.tmp.name) / sd.MODEL_NAME
        bad.write_bytes(b"not an onnx model")
        with unittest.mock.patch.object(sd, "model_paths", lambda: [bad]):
            self.assertEqual(sd.detect_elements(str(self.img), Rect(0, 0, 10, 10)), [])
            self.assertTrue(sd._failed)
            self.assertIsNone(sd.shared())  # remembered: no retry storm every step

    def test_env_path_and_meta(self):
        m = pathlib.Path(self.tmp.name) / "x.onnx"
        m.write_bytes(b"")
        m.with_suffix(".json").write_text('{"thresh": 0.5, "size": 512}')
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_SCREEN_DET": str(m)}):
            self.assertEqual(sd.find_model(), m)
        meta = sd.load_meta(m)
        self.assertEqual((meta["thresh"], meta["size"], meta["stride"]), (0.5, 512, 4))

    def test_threads_come_from_the_card(self):
        with unittest.mock.patch.object(sd.os, "cpu_count", return_value=28), unittest.mock.patch.dict(os.environ):
            os.environ.pop("OBUNTU_SCREEN_DET_THREADS", None)
            self.assertEqual([sd.thread_count(m) for m in ({}, {"threads": 4}, {"threads": "x"}, {"threads": 1})], [8, 4, 8, 2])
            os.environ["OBUNTU_SCREEN_DET_THREADS"] = "3"
            self.assertEqual(sd.thread_count({"threads": 4}), 3)
        with unittest.mock.patch.object(sd.os, "cpu_count", return_value=4):
            self.assertEqual(sd.thread_count({"threads": 4}), 2)

    def test_detector_failure_mid_run_returns_nothing(self):
        class Boom:
            meta = sd.DEFAULT_META

            def detect(self, _p):
                raise RuntimeError("bad input")
        sd._shared = Boom()
        self.assertEqual(sd.detect_elements(str(self.img), Rect(0, 0, 10, 10)), [])


@unittest.skipUnless(HAVE_NP, "numpy not installed")
class PreprocessTests(unittest.TestCase):
    """The input is padded to a multiple of 32 (not to a square): same boxes, about half the work."""

    def _det(self, size=1024):
        d = object.__new__(sd.Detector)          # no onnxruntime needed for preprocessing
        d.meta = dict(sd.DEFAULT_META, size=size)
        return d

    def _shot(self, w, h):
        from PIL import Image
        p = pathlib.Path(tempfile.mkdtemp()) / "s.png"
        Image.new("RGB", (w, h), (10, 20, 30)).save(p)
        return str(p)

    def test_wide_screen_is_not_padded_to_a_square(self):
        x, scale = self._det().preprocess(self._shot(1920, 1080))
        self.assertEqual(x.shape, (1, 3, 576, 1024))
        self.assertAlmostEqual(scale, 1024 / 1920)

    def test_tall_window_and_small_images(self):
        x, _ = self._det().preprocess(self._shot(600, 1000))
        self.assertEqual(x.shape[2:], (1024, 640))
        x, _ = self._det().preprocess(self._shot(40, 40))
        self.assertEqual(x.shape[2] % 32, 0)

    def test_size_override(self):
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_SCREEN_DET_SIZE": "768"}):
            x, scale = self._det().preprocess(self._shot(1920, 1080))
        self.assertEqual(x.shape, (1, 3, 448, 768))
        with unittest.mock.patch.dict(os.environ, {"OBUNTU_SCREEN_DET_SIZE": "banana"}):
            self.assertEqual(self._det().input_size(), 1024)


@unittest.skipUnless(HAVE_NP, "numpy not installed")
class DecodeTests(unittest.TestCase):
    def test_decode_peak_box(self):
        import numpy as np
        C, H, W = 10, 16, 16
        heat = np.full((C, H, W), -8.0, np.float32)
        heat[0, 5, 7] = 4.0            # strong button peak at (7,5)
        heat[0, 5, 8] = 3.0            # neighbour: suppressed by the 3x3 peak keep
        heat[6, 12, 2] = -0.2          # weak icon (sigmoid 0.45) above 0.34
        size = np.zeros((2, H, W), np.float32)
        size[:, 5, 7] = (np.log(10.0), np.log(4.0))   # 40 x 16 px at stride 4
        off = np.zeros((2, H, W), np.float32)
        off[:, 5, 7] = (0.5, 0.25)
        dets = sd.decode(heat, size, off, stride=4, thresh=0.34)
        self.assertEqual(len(dets), 2)
        x1, y1, x2, y2, c, s = dets[0]
        self.assertEqual(c, 0)
        self.assertAlmostEqual((x1 + x2) / 2, (7 + 0.5) * 4, places=3)
        self.assertAlmostEqual((y1 + y2) / 2, (5 + 0.25) * 4, places=3)
        self.assertAlmostEqual(x2 - x1, 40, places=2)
        self.assertAlmostEqual(y2 - y1, 16, places=2)
        self.assertGreater(s, 0.98)
        self.assertEqual(dets[1][4], 6)
        self.assertEqual(sd.decode(heat, size, off, stride=4, thresh=0.5)[1:], [])


if __name__ == "__main__":
    unittest.main()
