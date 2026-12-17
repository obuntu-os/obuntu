#!/usr/bin/env python3
"""Offline tests for voice.turn (end-of-turn detection): the policy is pure; the streaming detector is tested
with fake models and synthetic audio when numpy is installed (the models themselves are never needed)."""
from __future__ import annotations
import pathlib as _pl  # noqa: E402  test sandbox first
import sys as _sys  # noqa: E402
_sys.path.insert(0, str(next(p for p in _pl.Path(__file__).resolve().parents if (p / "obuntu_testenv.py").is_file())))
import obuntu_testenv  # noqa: E402,F401

import os
import pathlib
import sys
import tempfile
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))  # .../lib/obuntu

from voice import turn as T  # noqa: E402

try:
    import numpy as np
except ImportError:      # the system python of the unit-test runner has no numpy: those tests are skipped there
    np = None


class PolicyTests(unittest.TestCase):
    def test_no_model_keeps_the_fixed_pause(self):
        self.assertFalse(T.policy(0.3, None, legacy_pause=0.45))
        self.assertTrue(T.policy(0.46, None, legacy_pause=0.45))

    def test_finished_turn_answers_fast(self):
        self.assertFalse(T.policy(0.1, 0.99))                 # never before the minimum pause
        self.assertTrue(T.policy(0.31, 0.9))

    def test_unfinished_turn_is_waited_for(self):
        self.assertFalse(T.policy(1.5, 0.05))
        self.assertFalse(T.policy(2.0, 0.05))
        self.assertTrue(T.policy(2.2, 0.05))                  # but not for ever

    def test_doubtful_turn_gets_the_middle_pause(self):
        self.assertFalse(T.policy(0.4, 0.7))      # unsure (0.3-0.8): the old fixed pause, not the fast one
        self.assertTrue(T.policy(0.46, 0.7))
        self.assertFalse(T.policy(1.0, 0.45, legacy_pause=1.2))   # (the caller's own pause, e.g. 1.2 s to flush a request)
        self.assertTrue(T.policy(1.21, 0.45, legacy_pause=1.2))

    def test_custom_settings(self):
        cfg = {"turn_patience": 3.0, "turn_end_p": 0.9}
        self.assertFalse(T.policy(2.5, 0.1, cfg))
        self.assertTrue(T.policy(3.1, 0.1, cfg))
        self.assertFalse(T.policy(0.4, 0.85, cfg))            # 0.85 < 0.9: doubtful: only the old fixed pause (0.45 s) applies


class ModelLookupTests(unittest.TestCase):
    def test_find_models_needs_both_files(self):
        with tempfile.TemporaryDirectory() as d:
            old = os.environ.get("OBUNTU_TURN_DIR")
            os.environ["OBUNTU_TURN_DIR"] = d
            try:
                self.assertIsNone(T.find_models())
                (pathlib.Path(d) / "silero_vad.onnx").write_bytes(b"x")
                self.assertIsNone(T.find_models())
                (pathlib.Path(d) / "smart-turn-v3.2-cpu.onnx").write_bytes(b"x")
                self.assertEqual(T.find_models(), pathlib.Path(d))
                self.assertIsNone(T.EndOfTurn.load())          # garbage files never raise: the caller keeps the fixed pause
            finally:
                os.environ.pop("OBUNTU_TURN_DIR", None) if old is None else os.environ.__setitem__("OBUNTU_TURN_DIR", old)


@unittest.skipIf(np is None, "numpy not installed")
class FrontEndTests(unittest.TestCase):
    def test_mel_shape_and_range(self):
        a = (0.2 * np.sin(2 * np.pi * 300 * np.arange(16000 * 3) / 16000)).astype(np.float32)
        m = T.log_mel(a)
        self.assertEqual(m.shape, (80, 800))
        self.assertTrue(np.isfinite(m).all())
        self.assertLessEqual(float(m.max()), 2.5)

    def test_filterbank_is_slaney_normalised(self):
        f = T.mel_filters()
        self.assertEqual(f.shape, (80, 201))
        self.assertTrue((f >= 0).all())
        self.assertAlmostEqual(float(T._hz_to_mel(1000.0)), 15.0, places=6)

    def test_silence_and_long_audio_do_not_crash(self):
        self.assertEqual(T.log_mel(np.zeros(0, dtype=np.float32)).shape, (80, 800))
        self.assertEqual(T.log_mel(np.zeros(16000 * 20, dtype=np.float32)).shape, (80, 800))


class FakeVAD:
    """speech where the frame is loud"""
    def reset(self):
        pass

    def prob(self, frame):
        return 0.95 if float(np.abs(frame).mean()) > 0.01 else 0.02


class FakeTurn:
    def __init__(self, p):
        self.p, self.calls, self.last_len = p, 0, 0

    def prob_done(self, audio):
        self.calls += 1
        self.last_len = len(audio)
        return self.p


def pcm(seconds, loud):
    n = int(16000 * seconds)
    x = (np.sin(np.arange(n) * 0.2) * (12000 if loud else 0)).astype("<i2")
    return x.tobytes()


@unittest.skipIf(np is None, "numpy not installed")
class StreamTests(unittest.TestCase):
    def run_audio(self, p, speech=1.0, quiet=3.0, step=0.1):
        t = FakeTurn(p)
        e = T.EndOfTurn(FakeVAD(), t)
        e.feed(pcm(speech, True))
        at = None
        for i in range(int(quiet / step)):
            e.feed(pcm(step, False))
            if at is None and e.done():
                at = round((i + 1) * step, 2)
        return at, t, e

    def test_finished_speech_ends_after_the_minimum_pause(self):
        at, t, _ = self.run_audio(0.95)
        self.assertLessEqual(at, 0.6)
        self.assertEqual(t.calls, 1)                         # judged once per pause

    def test_unfinished_speech_is_waited_for(self):
        at, _, _ = self.run_audio(0.05)
        self.assertGreaterEqual(at, 2.0)
        self.assertLessEqual(at, 2.5)

    def test_nothing_heard_is_never_a_turn(self):
        at, t, e = self.run_audio(0.9, speech=0.0)
        self.assertIsNone(at)
        self.assertEqual(t.calls, 0)

    def test_only_the_tail_after_speech_is_judged(self):
        at, t, e = self.run_audio(0.05, speech=1.0, quiet=1.5)
        self.assertLessEqual(t.last_len, int(16000 * (1.0 + T.EVAL_TAIL_S + 0.05)))

    def test_new_speech_cancels_the_pause(self):
        t = FakeTurn(0.95)
        e = T.EndOfTurn(FakeVAD(), t)
        e.feed(pcm(1.0, True))
        e.feed(pcm(0.2, False))
        e.feed(pcm(0.5, True))
        self.assertTrue(e.speaking)
        self.assertFalse(e.done())

    def test_reset(self):
        _, _, e = self.run_audio(0.9)
        e.reset()
        self.assertFalse(e.heard)
        self.assertFalse(e.done())


if __name__ == "__main__":
    unittest.main()
