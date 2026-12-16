"""Unit tests for computer/perception.py's settled screen capture (no display, grim or Hyprland).

    cd overlay/usr/local/lib/obuntu && python3 -m unittest -q computer.perception_tests
"""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first: temp HOME/XDG_*, never the live session
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import os
import pathlib
import tempfile
import unittest
from unittest import mock

from computer import Rect, perception


class FakeScreen:
    """Each capture writes a file whose 'picture' is the next frame; dhash reads it back."""

    def __init__(self, frames: list[str], tmp: str) -> None:
        self.frames, self.tmp, self.shots, self.n = list(frames), tmp, [], 0

    def capture(self, region):
        frame = self.frames[min(self.n, len(self.frames) - 1)]
        self.n += 1
        path = os.path.join(self.tmp, f"shot{self.n}.png")
        pathlib.Path(path).write_text(frame)
        self.shots.append(path)
        return path, region or Rect(0, 0, 100, 100)

    @staticmethod
    def dhash(path: str) -> str:
        return pathlib.Path(path).read_text()


HUB = "ffff0000ffff0000"      # the AI Hub still fading out
FADING = "ffff0000ffff0030"   # same picture, 2 bits off (fade step)
DESKTOP = "0000ffff0000ffff"  # what is really on screen


class CaptureSettledTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="perc-")
        self.sleeps: list[float] = []

    def tearDown(self):
        for p in pathlib.Path(self.tmp).iterdir():
            p.unlink()
        os.rmdir(self.tmp)

    def run_capture(self, frames, settled_ms=None):
        scr = FakeScreen(frames, self.tmp)
        path, _ = perception.capture_settled(Rect(0, 0, 100, 100), settled_ms=settled_ms, capture=scr.capture,
                                             dhash=scr.dhash, sleep=self.sleeps.append)
        return scr, path

    def test_stale_frame_after_hub_closes_is_not_returned(self):
        # Live-check bug: computer_observe OCR'd the AI Hub after it had closed.
        scr, path = self.run_capture([HUB, DESKTOP, DESKTOP])
        self.assertEqual(scr.dhash(path), DESKTOP)
        self.assertEqual(scr.n, 3)
        self.assertEqual([p for p in scr.shots if os.path.exists(p)], [path])   # older shots deleted

    def test_still_screen_costs_one_extra_shot(self):
        scr, path = self.run_capture([DESKTOP, DESKTOP])
        self.assertEqual(scr.n, 2)
        self.assertEqual(self.sleeps, [perception.CONFIRM_GAP_S])

    def test_small_change_counts_as_still(self):
        scr, _ = self.run_capture([HUB, FADING, DESKTOP])
        self.assertEqual(scr.n, 2)

    def test_never_settles_gives_up(self):
        frames = [f"{i:016x}" * 1 for i in (0x0, 0xffff, 0xffff0000, 0xffff00000000, 0xff00ff00ff00ff00)]
        scr, path = self.run_capture(frames)
        self.assertEqual(scr.n, perception.CONFIRM_MAX_SHOTS)
        self.assertEqual(scr.dhash(path), frames[perception.CONFIRM_MAX_SHOTS - 1])

    def test_agent_layer_waits_out_the_animation_then_one_shot(self):
        scr, _ = self.run_capture([DESKTOP], settled_ms=100)
        self.assertEqual(scr.n, 1)
        self.assertAlmostEqual(self.sleeps[0], (perception.SETTLE_MS - 100) / 1000.0)

    def test_agent_layer_already_settled_no_wait(self):
        scr, _ = self.run_capture([DESKTOP], settled_ms=5000)
        self.assertEqual((scr.n, self.sleeps), (1, []))

    def test_failed_capture(self):
        path, _ = perception.capture_settled(None, capture=lambda r: ("", Rect(0, 0, 1, 1)), dhash=str,
                                             sleep=self.sleeps.append)
        self.assertEqual((path, self.sleeps), ("", []))

    def test_observe_ocr_uses_settled_capture_with_daemon_hint(self):
        ctx = ([], [], {"address": "0x1", "x": 0, "y": 0, "w": 400, "h": 300, "_settled_ms": 50}, (0, 0))
        seen = {}

        def fake_settled(region, *, settled_ms=None, **kw):
            seen["settled_ms"] = settled_ms
            return "", region
        env = {k: v for k, v in os.environ.items() if k != "WAYLAND_DISPLAY"}   # never read the clipboard
        with mock.patch.dict(os.environ, env, clear=True), \
                mock.patch.object(perception, "_agentd_snapshot", return_value=(ctx, None)), \
                mock.patch.object(perception, "capture_settled", side_effect=fake_settled):
            st = perception.observe_desktop(tier="ocr")
        self.assertEqual(seen["settled_ms"], 50)
        self.assertNotIn("_settled_ms", st.active_window)


class FakeWlPaste:
    def __init__(self, types="text/plain\nUTF8_STRING\n", text="Meet Jo at 10, write to owner@example.com " + "x" * 200):
        self.types, self.text, self.calls = types, text, []

    def __call__(self, argv, **kw):
        import subprocess
        self.calls.append(argv)
        if "--list-types" in argv:
            return subprocess.CompletedProcess(argv, 0 if self.types else 1, self.types, "")
        return subprocess.CompletedProcess(argv, 0, self.text, "")


def screen(clip_info="", clip_text=""):
    from computer import ScreenState
    return ScreenState(
        timestamp=0.0, monitors=[], cursor=(0, 0), elements=[], tiers_used=["hyprland"],
        windows=[{"address": "0x1", "class": "thunderbird", "title": "Re: my hospital results - Mail",
                  "workspace": "1", "focused": True},
                 {"address": "0x2", "class": "signal", "title": "Chat with my bank adviser", "workspace": "2"},
                 {"address": "0x3", "class": "dev.obuntu.ai", "title": "Obuntu AI", "workspace": "3"}],
        active_window={"address": "0x1", "class": "thunderbird", "title": "Re: my hospital results - mail me at owner@example.com",
                       "workspace": "1", "x": 0, "y": 0, "w": 800, "h": 600},
        clipboard_info=clip_info, clipboard_preview=clip_text)


class PrivacyTests(unittest.TestCase):
    """Live-check bug: computer_observe said 'PII-redacted' but returned the whole clipboard and the
    titles of every one of the owner's windows."""

    def setUp(self):
        self.env = mock.patch.dict(os.environ, {"WAYLAND_DISPLAY": "wayland-test"})
        self.env.start()
        self.which = mock.patch.object(perception.shutil, "which", return_value="/usr/bin/wl-paste")
        self.which.start()

    def tearDown(self):
        self.which.stop()
        self.env.stop()

    def test_clipboard_contents_never_read_by_default(self):
        wl = FakeWlPaste()
        info, text = perception.clipboard_state(run=wl)
        self.assertEqual((info, text), ("has text", ""))
        self.assertEqual(wl.calls, [["wl-paste", "--list-types"]])        # only MIME types, never contents

    def test_clipboard_opt_in_is_short_and_redacted(self):
        wl = FakeWlPaste()
        info, text = perception.clipboard_state(include_text=True, run=wl)
        self.assertEqual(info, f"has text, {len(wl.text)} chars")
        self.assertNotIn("owner@example.com", text)
        self.assertLessEqual(len(text), 120)

    def test_clipboard_kinds(self):
        self.assertEqual(perception.clipboard_state(run=FakeWlPaste(types=""))[0], "empty")
        self.assertEqual(perception.clipboard_state(run=FakeWlPaste(types="image/png\n"))[0], "has an image")

    def test_model_text_has_no_clipboard_or_foreign_titles(self):
        txt = perception.format_for_model(screen(clip_info="has text"), elements=[])
        self.assertIn("CLIPBOARD: has text (contents not shared)", txt)
        self.assertNotIn("bank adviser", txt)                         # other apps: class only
        self.assertIn("signal(ws:2)", txt)
        self.assertIn('dev.obuntu.ai("Obuntu AI"', txt)               # Obuntu's own window keeps its title
        self.assertIn("hospital results", txt)                        # the focused target app keeps its title...
        self.assertNotIn("owner@example.com", txt)                    # ...through the PII redactor

    def test_redaction_off_is_explicit(self):
        txt = perception.format_for_model(screen(), elements=[], redact=False)
        self.assertIn("bank adviser", txt)

    def test_observe_does_not_read_clipboard_unless_asked(self):
        ctx = ([], [], {"address": "0x1", "x": 0, "y": 0, "w": 400, "h": 300}, (0, 0))
        wl = FakeWlPaste()
        with mock.patch.object(perception, "_agentd_snapshot", return_value=(ctx, [])), \
                mock.patch.object(perception, "collect_atspi_elements", return_value=[]), \
                mock.patch.object(perception, "capture_settled", return_value=("", perception.Rect(0, 0, 1, 1))), \
                mock.patch.object(perception.subprocess, "run", side_effect=wl):
            st = perception.observe_desktop(tier="atspi")
        self.assertEqual((st.clipboard_info, st.clipboard_preview), ("has text", ""))
        self.assertTrue(all("--list-types" in c for c in wl.calls))


if __name__ == "__main__":
    unittest.main()
