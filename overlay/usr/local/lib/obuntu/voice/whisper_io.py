"""Shared faster-whisper helpers for obuntu-dictate and voice.dictate_live.

- load_wav(): decode PipeWire's 16-bit PCM WAV with the stdlib + numpy instead
  of faster-whisper's PyAV decoder. PyAV 15+ dropped arguments faster-whisper
  1.2 still passes (TypeError: ... 'metadata_errors'), which made every
  transcription fail silently.
- preload_cuda(): faster-whisper's CTranslate2 dlopen()s libcublas.so.12 and
  cuDNN 9 by soname. The pip wheels nvidia-cublas-cu12 / nvidia-cudnn-cu12
  (installed into the dictation venv by obuntu-install-item whisper on
  NVIDIA machines) aren't on the loader path, so preload them by full path.
- load_model(): load on the GPU and PROBE it with a tiny transcription
  (a failing CUDA setup only errors at first use), else fall back to CPU.
- transcribe_with_fallback(): one-shot helper built on load_model().
"""
from __future__ import annotations

import ctypes
import glob
import os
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


_CUDA_PRELOADED = False


def preload_cuda() -> None:
    global _CUDA_PRELOADED
    if _CUDA_PRELOADED:
        return
    _CUDA_PRELOADED = True
    for site in sys.path:
        base = os.path.join(site, "nvidia")
        if not os.path.isdir(base):
            continue
        # cuBLAS first (cuDNN links against it), then cuDNN's split libraries
        for pat in ("cublas/lib/libcublasLt.so.*", "cublas/lib/libcublas.so.*", "cudnn/lib/libcudnn*.so.*"):
            for lib in sorted(glob.glob(os.path.join(base, pat))):
                try:
                    ctypes.CDLL(lib, mode=ctypes.RTLD_GLOBAL)
                except OSError:
                    pass


# Large models are too slow on a CPU for live dictation; use this instead there
CPU_MODEL = "small.en"


def cpu_model_for(model_name: str) -> str:
    return CPU_MODEL if ("large" in model_name or "medium" in model_name) else model_name


def load_model(model_name: str, log=None, device: str = "auto"):
    """Return (model, device). Tries the GPU with a probe, then CPU int8.
    device="cpu" skips the GPU (e.g. on battery: CUDA keeps the dGPU awake)."""
    from faster_whisper import WhisperModel

    probe = np.zeros(SAMPLE_RATE, dtype=np.float32)
    cpu_name = cpu_model_for(model_name)
    attempts = [(cpu_name, "cpu", "int8"), ("base.en", "cpu", "int8")]
    if device != "cpu":
        preload_cuda()
        attempts = [(model_name, "auto", "auto")] + attempts
    last = None
    for name, device, compute in attempts:
        try:
            m = WhisperModel(name, device=device, compute_type=compute)
            # Force the encoder to run (VAD off) so a broken CUDA setup fails here
            list(m.transcribe(probe, language="en", vad_filter=False)[0])
            return m, (m.model.device if hasattr(m, "model") else device)
        except Exception as e:  # noqa: BLE001 - try the next, safer configuration
            last = e
            msg = f"obuntu-dictate: {name} on {device} unavailable: {e}"
            (log or (lambda x: print(x, file=sys.stderr)))(msg)
    raise RuntimeError(f"no usable Whisper model: {last}")


def _run(model, audio, vocab: str) -> str:
    segs, _ = model.transcribe(audio, language="en", vad_filter=True, initial_prompt=vocab or None)
    return " ".join(s.text.strip() for s in segs).strip()


def transcribe_with_fallback(audio, model_name: str, vocab: str = "") -> str:
    model, _ = load_model(model_name)
    return _run(model, audio, vocab)
