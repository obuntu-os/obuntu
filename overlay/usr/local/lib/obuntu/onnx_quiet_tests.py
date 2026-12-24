#!/usr/bin/env python3
"""onnx_quiet: only the duplicate-schema lines disappear, everything else on stderr survives."""
from __future__ import annotations

import os
import sys
import tempfile
import types
import unittest
from unittest import mock

import onnx_quiet

LINE = b"Schema error: Trying to register schema with name Abs (domain:  version: 1) from file ./old.cc line 1\n"


class OnnxQuiet(unittest.TestCase):
    def setUp(self) -> None:
        onnx_quiet._registered = False

    def open_with(self, writes: bytes, error: Exception | None = None):
        """Open a session with a stand-in onnxruntime whose C++ side writes `writes` to fd 2; -> (result, stderr)."""
        calls = []

        def made(path, sess_options=None, providers=None):
            calls.append((path, sess_options, providers))
            os.write(2, writes)
            if error:
                raise error
            return "session"

        saved = os.dup(2)
        with tempfile.TemporaryFile() as err:
            os.dup2(err.fileno(), 2)
            try:
                with mock.patch.dict(sys.modules, {"onnxruntime": types.SimpleNamespace(InferenceSession=made)}):
                    try:
                        got = onnx_quiet.session("/m.onnx", "opts")
                    except RuntimeError as exc:
                        got = exc
                os.write(2, b"after\n")
            finally:
                os.dup2(saved, 2)
                os.close(saved)
            err.seek(0)
            return got, err.read(), calls

    def test_noise_goes_and_real_messages_stay(self) -> None:
        got, err, calls = self.open_with((LINE + b"\n") * 629 + b"real warning\n\n" + LINE)
        self.assertEqual(got, "session")
        self.assertEqual(err, b"real warning\n\nafter\n")
        self.assertEqual(calls, [("/m.onnx", "opts", ["CPUExecutionProvider"])])

    def test_a_failed_model_still_says_why(self) -> None:
        got, err, _ = self.open_with(LINE + b"\nbad model\n", RuntimeError("no"))
        self.assertIsInstance(got, RuntimeError)
        self.assertEqual(err, b"bad model\nafter\n")
        self.assertFalse(onnx_quiet._registered)

    def test_only_the_first_session_is_held_back(self) -> None:
        self.open_with(LINE + b"\n")
        self.assertTrue(onnx_quiet._registered)
        _, err, _ = self.open_with(b"straight through\n")
        self.assertEqual(err, b"straight through\nafter\n")


if __name__ == "__main__":
    unittest.main()
