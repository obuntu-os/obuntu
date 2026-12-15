"""Shared faster-whisper helpers for obuntu-dictate and dictate_live.

- load_wav(): decode PipeWire's 16-bit PCM WAV with the stdlib + numpy instead
  of faster-whisper's PyAV decoder. PyAV 15+ dropped arguments faster-whisper
  1.2 still passes (TypeError: ... 'metadata_errors'), which made every
  transcription fail silently.
- transcribe_with_fallback(): try the requested model on the GPU, and if
  loading OR transcription fails (missing CUDA libs, out of VRAM, dGPU
  asleep), retry on the CPU instead of returning nothing.
"""
from __future__ import annotations

import sys
import wave

import numpy as np

SAMPLE_RATE = 16000


def load_wav(path: str) -> "np.ndarray":
    with wave.open(path, "rb") as w:
        rate, ch, width = w.getframerate(), w.getnchannels(), w.getsampwidth()
        raw = w.readframes(w.getnframes())
    if width == 2:
        a = np.frombuffer(raw, dtype=np.int16).astype(np.float32) / 32768.0
    elif width == 4:
        a = np.frombuffer(raw, dtype=np.int32).astype(np.float32) / 2147483648.0
    else:
        a = (np.frombuffer(raw, dtype=np.uint8).astype(np.float32) - 128.0) / 128.0
    if ch > 1:
        a = a.reshape(-1, ch).mean(axis=1)
    if rate != SAMPLE_RATE and len(a):
        # Linear resample is plenty for speech recognition
        n = int(round(len(a) * SAMPLE_RATE / rate))
        a = np.interp(np.linspace(0, len(a) - 1, n), np.arange(len(a)), a).astype(np.float32)
    return a


def _run(model, audio, vocab: str) -> str:
    segs, _ = model.transcribe(audio, language="en", vad_filter=True, initial_prompt=vocab or None)
    return " ".join(s.text.strip() for s in segs).strip()


def transcribe_with_fallback(audio, model_name: str, vocab: str = "") -> str:
    from faster_whisper import WhisperModel

    attempts = [(model_name, "auto", "auto"), (model_name, "cpu", "int8"), ("base.en", "cpu", "int8")]
    last = None
    for name, device, compute in attempts:
        try:
            return _run(WhisperModel(name, device=device, compute_type=compute), audio, vocab)
        except Exception as e:  # noqa: BLE001 - try the next, safer configuration
            last = e
            print(f"obuntu-dictate: {name} on {device} failed: {e}", file=sys.stderr)
    raise RuntimeError(f"all transcription attempts failed: {last}")
