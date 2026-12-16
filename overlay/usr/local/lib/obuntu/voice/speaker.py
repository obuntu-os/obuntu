"""Obuntu Voice speaker recognition: who is speaking (local, CPU, about 0.1 s a phrase).

Model: WeSpeaker CAM++ large-margin speaker embedding (512 dims, 29 MB ONNX), trained on
VoxCeleb2-dev. Model and toolkit Apache-2.0; VoxCeleb is CC BY 4.0 "for commercial/research
purposes" (attribution in the model folder's NOTICE). ~50-100 ms for a 2-3 s phrase on 2 CPU
threads (chosen over ResNet34-LM, which is ~3x slower at the same accuracy on our check).
Installed by `obuntu-model-fetch speaker` into
    ~/.local/share/obuntu/models/speaker/   or   /usr/share/obuntu/models/speaker/
(or $OBUNTU_SPEAKER_MODEL = a .onnx file). Runs with onnxruntime when it is importable
(the voice venv has it: faster-whisper needs it). No model or no onnxruntime: the
feature is simply off and Obuntu Voice works as before.

Features: Kaldi-compatible 80-bin log-mel filterbank in numpy (25 ms / 10 ms frames,
povey window, pre-emphasis 0.97, no dither) + mean normalisation, as WeSpeaker expects.
No torch / torchaudio at runtime. Audio is never written anywhere by this module.
"""
from __future__ import annotations

import math
import os
import pathlib
import threading

RATE = 16000
MIN_SECONDS = 0.8           # shorter phrases are not identified (the session's last speaker is kept)
MAX_SECONDS = 8.0           # longer phrases: the middle 8 s is plenty and keeps it fast
MODEL_DIRS = (
    pathlib.Path(os.environ.get("XDG_DATA_HOME", str(pathlib.Path.home() / ".local/share"))) / "obuntu/models/speaker",
    pathlib.Path("/usr/share/obuntu/models/speaker"),
)
MODEL_NAME = "WeSpeaker CAM++ (VoxCeleb2)"
THREADS = max(1, min(2, int(os.environ.get("OBUNTU_SPEAKER_THREADS", "2") or 2)))   # never more than 2 cores

_mel_cache: dict = {}


def _mel_banks(num_bins: int = 80, n_fft: int = 512, rate: int = RATE, low: float = 20.0, high: float = 0.0):
    import numpy as np
    key = (num_bins, n_fft, rate, low, high)
    if key in _mel_cache:
        return _mel_cache[key]
    nyq = rate / 2
    high = nyq + high if high <= 0 else high

    def mel(f):
        return 1127.0 * np.log(1.0 + np.asarray(f, dtype=np.float64) / 700.0)
    n = n_fft // 2
    bin_w = rate / n_fft
    ml, mh = mel(low), mel(high)
    delta = (mh - ml) / (num_bins + 1)
    m = mel(np.arange(n) * bin_w)                              # mel of each FFT bin (no Nyquist bin)
    left = ml + np.arange(num_bins)[:, None] * delta
    center = left + delta
    right = center + delta
    up = (m[None, :] - left) / (center - left)
    down = (right - m[None, :]) / (right - center)
    w = np.maximum(0.0, np.minimum(up, down))
    w = np.where((m[None, :] > left) & (m[None, :] < right), w, 0.0)
    w = np.concatenate([w, np.zeros((num_bins, 1))], axis=1)    # Nyquist bin: weight 0 (as Kaldi / torchaudio)
    _mel_cache[key] = w.astype(np.float32)
    return _mel_cache[key]


def fbank(audio, rate: int = RATE, num_bins: int = 80):
    """Kaldi-style log-mel fbank, mean-normalised. audio: float [-1, 1] mono at 16 kHz.
    Returns float32 [frames, num_bins] (empty when shorter than one 25 ms frame)."""
    import numpy as np
    x = np.asarray(audio, dtype=np.float64) * 32768.0            # Kaldi works on 16-bit sample values
    flen, shift, n_fft = int(rate * 0.025), int(rate * 0.010), 512
    if len(x) < flen:
        return np.zeros((0, num_bins), dtype=np.float32)
    n = 1 + (len(x) - flen) // shift
    idx = np.arange(flen)[None, :] + shift * np.arange(n)[:, None]
    fr = x[idx]
    fr = fr - fr.mean(axis=1, keepdims=True)                     # remove DC offset
    fr = np.concatenate([fr[:, :1] * (1 - 0.97), fr[:, 1:] - 0.97 * fr[:, :-1]], axis=1)   # pre-emphasis
    win = (0.5 - 0.5 * np.cos(2 * math.pi * np.arange(flen) / (flen - 1))) ** 0.85       # povey
    fr = fr * win
    spec = np.abs(np.fft.rfft(fr, n=n_fft, axis=1)) ** 2
    # einsum without BLAS: a multi-threaded OpenBLAS GEMM here would grab every core
    mel = np.einsum("tf,mf->tm", spec, _mel_banks(num_bins, n_fft, rate).astype(np.float64), optimize=False)
    feats = np.log(np.maximum(mel, np.finfo(np.float32).eps)).astype(np.float32)
    return feats - feats.mean(axis=0, keepdims=True)


def find_model() -> pathlib.Path | None:
    env = os.environ.get("OBUNTU_SPEAKER_MODEL")
    if env:
        p = pathlib.Path(env)
        return p if p.is_file() else None
    for d in MODEL_DIRS:
        if d.is_dir():
            c = sorted(d.glob("*.onnx"))
            if c:
                return c[0]
    return None


class OnnxEmbedder:
    """Speaker embedding with onnxruntime on the CPU (at most 2 threads; never wakes the GPU)."""

    name = MODEL_NAME

    def __init__(self, path: pathlib.Path):
        import onnxruntime as ort  # noqa: F401  (ImportError = feature off)
        so = ort.SessionOptions()
        so.intra_op_num_threads = THREADS
        so.inter_op_num_threads = 1
        so.execution_mode = ort.ExecutionMode.ORT_SEQUENTIAL
        so.log_severity_level = 3
        self.sess = ort.InferenceSession(str(path), so, providers=["CPUExecutionProvider"])
        self.input = self.sess.get_inputs()[0].name
        self.path = path
        self.lock = threading.Lock()

    def embed(self, audio) -> list[float] | None:
        """audio: float32 numpy [-1, 1] at 16 kHz -> unit-length embedding, or None when too short."""
        import numpy as np
        a = np.asarray(audio, dtype=np.float32)
        if len(a) < MIN_SECONDS * RATE:
            return None
        if len(a) > MAX_SECONDS * RATE:
            s = (len(a) - int(MAX_SECONDS * RATE)) // 2
            a = a[s:s + int(MAX_SECONDS * RATE)]
        f = fbank(a)
        if len(f) < 50:
            return None
        with self.lock:
            out = self.sess.run(None, {self.input: f[None, :, :]})[0][0]
        v = out.astype(np.float64)
        nrm = float(np.linalg.norm(v)) or 1.0
        return [float(x) for x in v / nrm]


_backend = None
_backend_error = ""
_backend_lock = threading.Lock()


def backend():
    """The embedder, loaded once; None when the model or onnxruntime is missing (feature off)."""
    global _backend, _backend_error
    with _backend_lock:
        if _backend is not None:
            return _backend
        path = find_model()
        if path is None:
            _backend_error = "the speaker recognition model isn't installed"
            return None
        try:
            _backend = OnnxEmbedder(path)
            _backend_error = ""
        except Exception as e:  # noqa: BLE001  (onnxruntime / numpy missing, broken file)
            _backend_error = f"speaker recognition can't run here: {e}"[:200]
            return None
        return _backend


def status() -> dict:
    b = backend()
    p = find_model()
    return {"available": b is not None, "model": MODEL_NAME if p else "", "path": str(p or ""),
            "reason": "" if b is not None else _backend_error}


def pcm_to_float(pcm: bytes):
    import numpy as np
    return np.frombuffer(pcm[: len(pcm) // 2 * 2], dtype=np.int16).astype(np.float32) / 32768.0
