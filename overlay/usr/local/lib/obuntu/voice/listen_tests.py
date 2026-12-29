#!/usr/bin/env python3
"""Unit tests for voice.listen."""
from __future__ import annotations

import pathlib
import sys
import tempfile
import unittest
from unittest import mock

if not __package__:
    sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

from voice import listen


class FakeWakeModel:
    name = "fake"

    def transcribe(self, pcm: bytes, prompt: str = "") -> str:
        return "Hey Obuntu, open the terminal."


class ListenDryRunTests(unittest.TestCase):
    def test_dry_run_does_not_overwrite_live_state(self):
        with tempfile.TemporaryDirectory() as tmp:
            state = pathlib.Path(tmp) / "voice-listen.json"
            state.write_text('{"heard": "previous", "on": false}\n', encoding="utf-8")
            events = []
            seg = b"\x00\x00" * listen.RATE  # 1.0 s PCM (> 0.45 s minimum)
            with mock.patch.object(listen, "STATE", state), \
                 mock.patch.object(listen, "identify_speaker", return_value=None), \
                 mock.patch("voice.engine.daemon_up_and_send") as send:
                listen.handle_segment(seg, FakeWakeModel(), dry_run=True, emit=events.append)
            self.assertEqual(state.read_text(encoding="utf-8"), '{"heard": "previous", "on": false}\n')
            send.assert_not_called()
            self.assertTrue(events and events[0]["woken"])

    def test_live_run_updates_state_and_hands_off(self):
        with tempfile.TemporaryDirectory() as tmp:
            state = pathlib.Path(tmp) / "voice-listen.json"
            events = []
            seg = b"\x00\x00" * listen.RATE
            with mock.patch.object(listen, "RUNTIME", pathlib.Path(tmp)), \
                 mock.patch.object(listen, "STATE", state), \
                 mock.patch.object(listen, "identify_speaker", return_value=None), \
                 mock.patch("voice.engine.daemon_up_and_send") as send:
                listen.handle_segment(seg, FakeWakeModel(), dry_run=False, emit=events.append)
            self.assertIn("Hey Obuntu, open the terminal.", state.read_text(encoding="utf-8"))
            send.assert_called_once()


if __name__ == "__main__":
    unittest.main()
