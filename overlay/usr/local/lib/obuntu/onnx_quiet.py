"""Open an onnxruntime session without Ubuntu's wall of noise.

Ubuntu 26.04's onnxruntime registers the ONNX operator schemas twice (once itself, once through the shared
libonnx), and the C++ library writes one "Schema error: Trying to register schema ..." line per operator to
stderr when the first model of a process is opened: 629 harmless lines, in every terminal and in the journal.
No onnxruntime log setting reaches them, so stderr is held back while the session opens and everything that
is not one of those lines is passed on.
"""
from __future__ import annotations

import os
import sys
import tempfile
import threading
from typing import Any

NOISE = b"Schema error: Trying to register schema with name "
_lock = threading.Lock()
_registered = False      # the schemas register once per process: later sessions are quiet by themselves


def keep(raw: bytes) -> bytes:
    """What is left of captured stderr without the schema lines (each is followed by an empty line)."""
    out: list[bytes] = []
    skip_blank = False
    for line in raw.splitlines(keepends=True):
        if line.startswith(NOISE):
            skip_blank = True
            continue
        if skip_blank and not line.strip():
            skip_blank = False
            continue
        skip_blank = False
        out.append(line)
    return b"".join(out)


def session(path: Any, options: Any = None, providers: tuple[str, ...] = ("CPUExecutionProvider",)) -> Any:
    """onnxruntime.InferenceSession(path), quietly. ImportError when onnxruntime is not installed."""
    global _registered
    import onnxruntime as ort  # type: ignore  # optional dependency

    def make() -> Any:
        return ort.InferenceSession(str(path), sess_options=options, providers=list(providers))

    with _lock:
        if _registered:
            return make()
        try:
            sys.stderr.flush()
        except (AttributeError, OSError, ValueError):
            pass
        try:
            saved = os.dup(2)
        except OSError:              # no stderr at all: nothing to keep quiet
            return make()
        with tempfile.TemporaryFile() as tmp:
            os.dup2(tmp.fileno(), 2)
            try:
                made = make()
                _registered = True
                return made
            finally:
                os.dup2(saved, 2)
                os.close(saved)
                tmp.seek(0)
                rest = keep(tmp.read())
                if rest:
                    os.write(2, rest)
