"""End-of-turn detection for the voice assistant (Experimental, optional).

Why: a fixed pause (0.45 s) ends a request too early when you stop to think ("open the browser and ...") and
too late when you are plainly finished. Two small on-device models fix both:

  * Silero VAD (MIT)      is it speech right now?                       ~0.1 ms per 32 ms of audio
  * Smart Turn v3.2 (BSD-2) has the speaker finished their turn?        ~12-60 ms on a CPU, once per pause
    (a Whisper-Tiny encoder that listens to the last 8 s: rising or falling pitch, filler sounds, a trailing
    "and", a finished sentence), so it works on how it SOUNDS, not on the words.

Policy (pure, `policy()`): after a short pause, a clearly-finished turn is answered at once (0.3 s instead of
0.45-1.2 s); a clearly-unfinished one is waited for (up to `turn_patience`, 2.1 s); a doubtful one gets the old
fixed pause. Missing models, no numpy or onnxruntime: `EndOfTurn.load()` returns None and the caller keeps the
fixed pause -- nothing else changes. Models are fetched with `obuntu-model-fetch turn` (pinned sha256), never
shipped in git.

Licences: Silero VAD MIT (Silero Team); Smart Turn BSD-2-Clause (Daily / pipecat-ai). Feature extraction
below is our own numpy implementation of the Whisper log-mel front end (checked against the reference
extractor in tests/tools, see docs/models/voice-duplex.md).
"""
from __future__ import annotations

import os
import pathlib
import time
from typing import Any

RATE = 16000
FRAME = 512                    # Silero v5 frame at 16 kHz (32 ms)
CONTEXT = 64                   # samples of the previous frame the model wants in front of each one
WINDOW_S = 8                   # Smart Turn looks at the last 8 s
EVAL_TAIL_S = 0.3              # judge the audio up to this long after the last speech (what the model was trained on)

DEFAULTS: dict[str, Any] = {
    "turn_min_pause": 0.30,    # earliest a turn may end (s of silence)
    "turn_end_p": 0.80,        # finished at least this surely -> answer now
    "turn_wait_p": 0.30,       # below this the speaker is clearly mid-sentence -> be patient
    "turn_patience": 2.1,      # the longest a clearly unfinished turn is waited for
}


def model_dirs() -> list[pathlib.Path]:
    out = []
    if os.environ.get("OBUNTU_TURN_DIR"):
        out.append(pathlib.Path(os.environ["OBUNTU_TURN_DIR"]))
    out.append(pathlib.Path.home() / ".local/share/obuntu/models/turn")
    out.append(pathlib.Path("/usr/share/obuntu/models/turn"))
    return out


def find_models() -> pathlib.Path | None:
    for d in model_dirs():
        if (d / "silero_vad.onnx").is_file() and (d / "smart-turn-v3.2-cpu.onnx").is_file():
            return d
    return None


# ------------------------------------------------------------------ the decision (pure, unit-tested)

def policy(silence_s: float, p_done: float | None, cfg: dict[str, Any] | None = None, legacy_pause: float = 0.45) -> bool:
    """True = the turn is over, hand it to the assistant now. silence_s = quiet time since the last speech,
    p_done = Smart Turn's probability that the speaker has finished (None = no model: the old fixed pause)."""
    c = {**DEFAULTS, **(cfg or {})}
    if p_done is None:
        return silence_s >= legacy_pause
    if silence_s < float(c["turn_min_pause"]):
        return False
    if p_done >= float(c["turn_end_p"]):
        return True
    if p_done < float(c["turn_wait_p"]):
        return silence_s >= max(legacy_pause, float(c["turn_patience"]))
    return silence_s >= legacy_pause                       # doubtful: exactly the old fixed pause, no worse than before


# ------------------------------------------------------------------ Whisper log-mel front end (numpy)

_MEL = None
_WIN = None


def _hz_to_mel(f):
    import numpy as np
    f = np.asarray(f, dtype=np.float64)
    logstep = np.log(6.4) / 27.0
    return np.where(f >= 1000.0, 15.0 + np.log(np.maximum(f, 1e-9) / 1000.0) / logstep, f / (200.0 / 3.0))


def _mel_to_hz(m):
    import numpy as np
    m = np.asarray(m, dtype=np.float64)
    logstep = np.log(6.4) / 27.0
    return np.where(m >= 15.0, 1000.0 * np.exp(logstep * (m - 15.0)), m * (200.0 / 3.0))


def mel_filters(n_mels: int = 80, n_fft: int = 400, sr: int = RATE):
    """Slaney-scale, slaney-normalised triangular filters (what Whisper and librosa use)."""
    import numpy as np
    freqs = np.linspace(0.0, sr / 2.0, n_fft // 2 + 1)
    hz = _mel_to_hz(np.linspace(_hz_to_mel(0.0), _hz_to_mel(sr / 2.0), n_mels + 2))
    fdiff = np.diff(hz)
    ramps = hz[:, None] - freqs[None, :]
    lower = -ramps[:-2] / fdiff[:-1, None]
    upper = ramps[2:] / fdiff[1:, None]
    w = np.maximum(0.0, np.minimum(lower, upper))
    w *= (2.0 / (hz[2: n_mels + 2] - hz[:n_mels]))[:, None]
    return w.astype(np.float32)


def log_mel(audio, seconds: int = WINDOW_S):
    """float32 audio (any length, 16 kHz) -> (80, seconds*100) features exactly as Smart Turn's extractor makes them:
    keep the last `seconds`, zero-mean / unit-variance the real samples, right-pad with zeros, Whisper log-mel."""
    global _MEL, _WIN
    import numpy as np
    n = seconds * RATE
    x = np.asarray(audio, dtype=np.float32)[-n:]
    n_real = x.size
    if x.size:
        x = (x - x.mean()) / np.sqrt(x.var() + 1e-7)
    x = np.concatenate([x, np.zeros(n - x.size, dtype=np.float32)])
    if _MEL is None:
        _MEL = mel_filters()
        _WIN = (0.5 - 0.5 * np.cos(2.0 * np.pi * np.arange(400) / 400.0)).astype(np.float32)
    xp = np.pad(x, 200, mode="reflect")
    frames = 1 + (xp.size - 400) // 160
    active = min(frames - 1, (n_real + 400) // 160 + 2)           # frames past the real audio are exactly zero: skip their FFTs
    idx = np.arange(400)[None, :] + 160 * np.arange(active)[:, None]
    spec = np.abs(np.fft.rfft(xp[idx] * _WIN, axis=1)) ** 2        # (active, 201)
    ls = np.full((80, frames - 1), -10.0, dtype=np.float64)        # log10(1e-10) for silence
    ls[:, :active] = np.log10(np.maximum(_MEL @ spec.T, 1e-10))
    ls = np.maximum(ls, ls.max() - 8.0)
    return ((ls + 4.0) / 4.0).astype(np.float32)


# ------------------------------------------------------------------ the two models

def _session(path: pathlib.Path):
    import onnxruntime as ort
    so = ort.SessionOptions()
    so.inter_op_num_threads = 1
    so.intra_op_num_threads = 2
    so.log_severity_level = 3
    return ort.InferenceSession(str(path), sess_options=so, providers=["CPUExecutionProvider"])


class SileroVAD:
    """Silero VAD v5, streaming: 512 samples in, speech probability out (the state is carried between calls)."""

    def __init__(self, path: pathlib.Path):
        import numpy as np
        self.np = np
        self.s = _session(path)
        self.reset()

    def reset(self) -> None:
        np = self.np
        self.state = np.zeros((2, 1, 128), dtype=np.float32)
        self.ctx = np.zeros((1, CONTEXT), dtype=np.float32)
        self.sr = np.array(RATE, dtype=np.int64)

    def prob(self, frame) -> float:
        np = self.np
        x = np.asarray(frame, dtype=np.float32).reshape(1, -1)
        x = np.concatenate([self.ctx, x], axis=1)
        out, self.state = self.s.run(None, {"input": x, "state": self.state, "sr": self.sr})
        self.ctx = x[:, -CONTEXT:]
        return float(out[0][0])


class SmartTurn:
    def __init__(self, path: pathlib.Path):
        self.s = _session(path)

    def prob_done(self, audio) -> float:
        """Probability (0..1) that the speaker has finished, from the last <= 8 s of 16 kHz float audio."""
        import numpy as np
        feats = log_mel(audio)[None, :, :]
        out = self.s.run(None, {"input_features": feats.astype(np.float32)})[0]
        return float(np.asarray(out).reshape(-1)[0])


# ------------------------------------------------------------------ the streaming detector

class EndOfTurn:
    """Feed it the microphone (16 kHz s16 mono bytes, any chunk size); ask `speaking`, `silence_s`, `done(cfg)`."""

    def __init__(self, vad: SileroVAD, turn: SmartTurn, cfg: dict[str, Any] | None = None):
        import numpy as np
        self.np = np
        self.vad, self.turn = vad, turn
        self.cfg = {**DEFAULTS, **(cfg or {})}
        self.ring = np.zeros(0, dtype=np.float32)       # the last WINDOW_S + a little seconds
        self.pending = np.zeros(0, dtype=np.float32)    # samples not yet a whole VAD frame
        self.total = 0                                  # samples seen
        self.last_voice_at = 0                          # sample index just after the last speech frame
        self.heard = False
        self.speaking = False
        self._below = 0
        self._p: float | None = None
        self._p_for = -1
        self.ms_last = 0.0

    @classmethod
    def load(cls, cfg: dict[str, Any] | None = None) -> "EndOfTurn | None":
        """None when the models, numpy or onnxruntime are missing (the caller keeps its fixed pause)."""
        try:
            d = find_models()
            if d is None:
                return None
            return cls(SileroVAD(d / "silero_vad.onnx"), SmartTurn(d / "smart-turn-v3.2-cpu.onnx"), cfg)
        except Exception:  # noqa: BLE001
            return None

    def reset(self) -> None:
        self.vad.reset()
        np = self.np
        self.ring, self.pending = np.zeros(0, dtype=np.float32), np.zeros(0, dtype=np.float32)
        self.total = self.last_voice_at = 0
        self.heard = self.speaking = False
        self._below, self._p, self._p_for = 0, None, -1

    def feed(self, pcm: bytes) -> bool:
        """Consume audio; returns whether speech is going on now."""
        np = self.np
        x = np.frombuffer(pcm[: len(pcm) // 2 * 2], dtype="<i2").astype(np.float32) / 32768.0
        self.ring = np.concatenate([self.ring, x])[-(WINDOW_S + 2) * RATE:]
        buf = np.concatenate([self.pending, x])
        while buf.size >= FRAME:
            frame, buf = buf[:FRAME], buf[FRAME:]
            self.total += FRAME
            p = self.vad.prob(frame)
            if p >= 0.5:
                self.speaking, self.heard, self._below = True, True, 0
                self.last_voice_at = self.total
            elif p < 0.35 and self.speaking:
                self._below += 1
                if self._below >= 3:                       # ~100 ms of quiet: speech has stopped
                    self.speaking = False
        self.pending = buf
        return self.speaking

    @property
    def silence_s(self) -> float:
        return 0.0 if self.speaking or not self.heard else (self.total - self.last_voice_at) / RATE

    def p_done(self) -> float | None:
        """Smart Turn's verdict for the current pause (computed once per pause, on the audio up to ~0.3 s after the last speech)."""
        if self.speaking or not self.heard:
            return None
        if self._p_for == self.last_voice_at:
            return self._p
        np = self.np
        behind = self.total - self.last_voice_at - int(EVAL_TAIL_S * RATE)       # samples of quiet beyond the tail
        audio = self.ring[: self.ring.size - behind] if behind > 0 else self.ring
        t0 = time.perf_counter()
        self._p = self.turn.prob_done(audio)
        self.ms_last = (time.perf_counter() - t0) * 1000.0
        self._p_for = self.last_voice_at
        return self._p

    def done(self, legacy_pause: float = 0.45) -> bool:
        """True when the turn is over now (silence long enough for what Smart Turn thinks of the pause)."""
        if self.speaking or not self.heard:
            return False
        s = self.silence_s
        if s < float(self.cfg["turn_min_pause"]):
            return False
        return policy(s, self.p_done(), self.cfg, legacy_pause)
