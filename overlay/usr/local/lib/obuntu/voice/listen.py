#!/usr/bin/env python3
"""Obuntu Voice hands-free listener ("always on"): waits for "Hey Obuntu …".

Low cost by design:
  - The microphone stream is gated by a cheap energy VAD (one RMS per 100 ms).
    Whisper runs ONLY after speech is detected, and only on the first 2.5 s of a
    phrase to look for the wake phrase; the rest is transcribed only when woken.
  - Wake listening always uses the CPU (a small int8 Whisper, 2 threads) so the
    NVIDIA GPU can stay asleep.
  - Pauses (and closes the microphone) on battery per voice.json "on_battery",
    while the screen is locked, while the mic is muted and while an Alt+Space
    session is already listening.
  - Everything is local: audio is never written to disk or sent anywhere.

When woken it hands the request to the Obuntu Voice service (voice/dictate_daemon.py)
which routes it like Alt+Space does: "Hey Obuntu, open Firefox" runs, "Hey
Obuntu, type see you soon" types, and a bare "Hey Obuntu" starts a listening
session for the request.

State for the top bar / HUD: $XDG_RUNTIME_DIR/obuntu/voice-listen.json
    {"on": bool, "listening": bool, "paused": "reason or ''", "model": "...", "heard": "...", "ts": n}

Usage:
  voice/listen.py                       run (systemd --user obuntu-voice-listen.service)
  voice/listen.py --source x.wav [--realtime] [--dry-run] [--json]
                                        feed a file instead of the mic (tests); --dry-run never
                                        contacts the Voice service, it prints what it would do
"""
from __future__ import annotations

import argparse
import array
import collections
import json
import math
import os
import pathlib
import signal
import subprocess
import sys
import threading
import time
import wave

if not __package__:  # run as a file: import voice.* from lib/obuntu, not from this folder
    sys.path[0] = str(pathlib.Path(__file__).resolve().parents[1])

RATE = 16000
CHUNK_MS = 100
CHUNK_BYTES = RATE * CHUNK_MS // 1000 * 2
RUNTIME = pathlib.Path(os.environ.get("XDG_RUNTIME_DIR", "/tmp")) / "obuntu"
STATE = RUNTIME / "voice-listen.json"
HUD = RUNTIME / "dictate-hud.json"
WAKE_WINDOW_S = 2.5


class EnergyVAD:
    """Adaptive-threshold energy VAD over 100 ms chunks. feed() returns a finished
    speech segment (bytes, with 300 ms pre-roll) or None."""

    def __init__(self, start_chunks: int = 3, end_chunks: int = 5, max_s: float = 12.0,
                 min_threshold: float = 300.0, ratio: float = 3.2):
        self.floor = None            # running noise floor (RMS)
        self.start_chunks = start_chunks
        self.end_chunks = end_chunks
        self.max_chunks = int(max_s * 1000 / CHUNK_MS)
        self.min_threshold = min_threshold
        self.ratio = ratio
        self.pre = collections.deque(maxlen=3)
        self.pending: list[bytes] = []   # loud chunks before speech is confirmed
        self.seg: list[bytes] | None = None
        self.quiet = 0
        self.level = 0.0

    @staticmethod
    def rms(buf: bytes) -> float:
        a = array.array("h")
        a.frombytes(buf[: len(buf) // 2 * 2])
        if not a:
            return 0.0
        try:
            import numpy as np
            x = np.frombuffer(a, dtype=np.int16).astype(np.float32)
            return float(np.sqrt(np.mean(x * x)))
        except ImportError:
            return math.sqrt(sum(s * s for s in a) / len(a))

    def threshold(self) -> float:
        return max(self.min_threshold, (self.floor or 0.0) * self.ratio)

    def feed(self, buf: bytes) -> bytes | None:
        r = self.rms(buf)
        self.level = r
        if self.floor is None:
            self.floor = r
        loud = r >= self.threshold()
        if self.seg is None:
            if loud:
                self.pending.append(buf)
                if len(self.pending) >= self.start_chunks:
                    self.seg = list(self.pre) + self.pending
                    self.pending = []
                    self.quiet = 0
                return None
            # not loud: drop a too-short burst (click, knock), learn the noise floor
            if self.pending:
                for b in self.pending:
                    self.pre.append(b)
                self.pending = []
            self.floor = 0.95 * self.floor + 0.05 * r
            self.pre.append(buf)
            return None
        self.seg.append(buf)
        self.quiet = 0 if loud else self.quiet + 1
        if self.quiet >= self.end_chunks or len(self.seg) >= self.max_chunks:
            out = b"".join(self.seg)
            self.seg = None
            self.quiet = 0
            self.pre.clear()
            return out
        return None


def write_state(**kw):
    try:
        RUNTIME.mkdir(parents=True, exist_ok=True)
        prev = {}
        try:
            prev = json.loads(STATE.read_text())
        except (OSError, ValueError):
            pass
        prev.update(kw, ts=time.time())
        tmp = STATE.with_suffix(".tmp")
        tmp.write_text(json.dumps(prev))
        os.replace(tmp, STATE)
    except OSError:
        pass


def other_session_listening() -> bool:
    try:
        return json.loads(HUD.read_text()).get("state") in ("listening", "loading", "finishing")
    except (OSError, ValueError):
        return False


def screen_locked() -> bool:
    try:
        return subprocess.run(["pgrep", "-x", "hyprlock"], stdout=subprocess.DEVNULL).returncode == 0
    except OSError:
        return False


def mic_muted() -> bool:
    try:
        r = subprocess.run(["wpctl", "get-volume", "@DEFAULT_AUDIO_SOURCE@"], capture_output=True, text=True, timeout=2)
        return "MUTED" in r.stdout
    except (OSError, subprocess.TimeoutExpired):
        return False


class WakeModel:
    """Small CPU Whisper for wake spotting. Reloads when voice.json / the models change."""

    def __init__(self, name: str | None = None):
        self.name = name or self.pick()
        self.model = None
        self.error = ""

    @staticmethod
    def pick() -> str:
        from voice import engine as ve
        w = str(ve.setting("wake_model") or "")
        if w:
            return w
        d = ve.model_for("dictation") or ""
        base = os.path.basename(d.rstrip("/")).lower()
        if any(k in base for k in ("tiny", "base", "small")) and "distil" not in base:
            return d          # the dictation model is already small: share it
        # a small Whisper the model finder downloaded (voice-models/dictation/fw-base.en, ...)
        root = pathlib.Path.home() / ".local/share/obuntu/voice-models/dictation"
        for mid in ("fw-base.en", "fw-tiny.en", "fw-small.en", "fw-base", "fw-small"):
            if (root / mid / "model.bin").exists():
                return str(root / mid)
        return "base.en"      # faster-whisper fetches it once (~145 MB); audio is never uploaded

    def load(self):
        if self.model is not None:
            return self.model
        p = pathlib.Path(self.name)
        if p.is_dir() and not (p / "model.bin").exists():
            from voice import engine as ve       # sherpa-onnx etc.: generic loader, CPU only
            self.model = ve.SpeechModel(self.name, "cpu")
            return self.model
        from faster_whisper import WhisperModel
        self.model = WhisperModel(self.name, device="cpu", compute_type="int8", cpu_threads=2)
        return self.model

    def transcribe(self, pcm: bytes, prompt: str = "Hey Obuntu, Obuntu.") -> str:
        import numpy as np
        m = self.load()
        audio = np.frombuffer(pcm, dtype=np.int16).astype(np.float32) / 32768.0
        if not hasattr(m, "feature_extractor"):
            return m.transcribe(audio, prompt)
        segs, _ = m.transcribe(audio, language="en", beam_size=1, vad_filter=False,
                               initial_prompt=prompt, condition_on_previous_text=False)
        return " ".join(s.text.strip() for s in segs).strip()


def handle_segment(seg: bytes, wm: WakeModel, dry_run: bool, emit) -> None:
    from voice import router as vr
    try:  # fast on-device command model (Experimental; off unless installed)
        from voice import s1 as _s1
        vr.QUICK_MODEL = _s1.suggest
    except Exception:  # noqa: BLE001
        pass
    from voice import engine as ve
    secs = len(seg) / (RATE * 2)
    if secs < 0.45:
        return
    head = seg[: int(WAKE_WINDOW_S * RATE) * 2]
    t0 = time.monotonic()
    head_text = wm.transcribe(head)
    woken, _ = vr.strip_wake(head_text)
    ev = {"event": "segment", "seconds": round(secs, 2), "head": head_text, "woken": woken,
          "whisper_s": round(time.monotonic() - t0, 2)}
    if not woken:
        emit(ev)
        return
    speaker = identify_speaker(seg)            # voice profiles: who woke Obuntu (None = not in use)
    prompt = "Hey Obuntu, Obuntu."
    if speaker and speaker.get("vocab"):
        prompt += " " + ", ".join(speaker["vocab"][:40]) + "."
    text = head_text if len(head) == len(seg) else wm.transcribe(seg, prompt)
    r = vr.route(text, {"wake_required": True, "editable": False})
    ev.update(text=text, kind=r["kind"], plan=ve.describe(r))
    if speaker is not None:
        ev.update(speaker=speaker.get("display_name") or "unknown", speaker_p=speaker.get("p", 0.0),
                  speaker_score=speaker.get("score", 0.0))
    emit(ev)
    if dry_run:
        return
    write_state(heard=text[-80:])
    if r["kind"] == "wake":
        ve.daemon_up_and_send("vstart wake")
    elif r["kind"] in ("command", "text", "stop"):
        req = {"text": text, "source": "wake"}
        if speaker is not None:   # only the match; the service re-reads the profile (permissions) itself
            req["speaker"] = {k: speaker.get(k) for k in ("id", "score", "margin", "p", "reason")}
        ve.daemon_up_and_send("handle " + json.dumps(req))


def identify_speaker(seg: bytes) -> dict | None:
    """Who said this phrase (voice profiles). None when recognition isn't in use or can't run:
    hands-free then behaves exactly as before."""
    try:
        from voice import profiles as vp
        if not vp.active():
            return None
        emb = vp.embed_pcm(seg)
        sp = vp.identify(emb) if emb else vp.unknown(reason="too short to recognise")
        vp.publish(sp)
        return sp
    except Exception as e:  # noqa: BLE001
        print(f"voice-listen: speaker recognition failed: {e}", file=sys.stderr, flush=True)
        return None


def pcm_from_wav(path: str) -> bytes:
    from voice.whisper_io import load_wav
    import numpy as np
    a = load_wav(path)
    return (np.clip(a, -1, 1) * 32767).astype(np.int16).tobytes()


def run(source: str | None, realtime: bool, dry_run: bool, as_json: bool) -> int:
    from voice import engine as ve
    stop = threading.Event()
    reload_flag = threading.Event()
    signal.signal(signal.SIGTERM, lambda *_: stop.set())
    signal.signal(signal.SIGINT, lambda *_: stop.set())
    signal.signal(signal.SIGHUP, lambda *_: reload_flag.set())

    def emit(ev):
        if as_json:
            print(json.dumps(ev), flush=True)
        elif ev.get("woken"):
            print(f"woke: {ev.get('text')!r} -> {ev.get('plan')}", flush=True)
        elif source:
            print(f"(not addressed) {ev.get('head')!r}", flush=True)

    wm = WakeModel()
    stamp = None

    def config_stamp():
        try:
            m = ve.CONFIG.stat().st_mtime
        except OSError:
            m = 0
        return (m, WakeModel.pick())

    if source:
        pcm = pcm_from_wav(source)
        vad = EnergyVAD()
        t_start = time.monotonic()
        for i in range(0, len(pcm), CHUNK_BYTES):
            if stop.is_set():
                break
            seg = vad.feed(pcm[i:i + CHUNK_BYTES])
            if seg is not None:
                handle_segment(seg, wm, dry_run, emit)
            if realtime:
                due = t_start + (i + CHUNK_BYTES) / (RATE * 2)
                time.sleep(max(0.0, due - time.monotonic()))
        # flush a phrase still open at the end of the file
        if vad.seg:
            handle_segment(b"".join(vad.seg), wm, dry_run, emit)
        return 0

    # Whisper + routing run on a worker thread so the microphone never stops being read:
    # a second "Hey Obuntu ..." said while the first is still being handled is not lost.
    import queue as _queue
    segq: _queue.Queue = _queue.Queue(maxsize=4)

    def seg_worker():
        while not stop.is_set():
            try:
                item = segq.get(timeout=0.5)
            except _queue.Empty:
                continue
            seg_bytes, model = item
            try:
                handle_segment(seg_bytes, model, dry_run, emit)
            except Exception as e:  # noqa: BLE001
                print(f"voice-listen: {e}", file=sys.stderr, flush=True)
                if "faster_whisper" in str(e) or isinstance(e, ImportError):
                    write_state(on=True, listening=False, paused="speech model missing")
                    stop.wait(60)

    threading.Thread(target=seg_worker, daemon=True).start()
    write_state(on=True, listening=False, paused="starting", model=wm.name)
    proc = None
    last_check = 0.0
    paused = "starting"
    vad = EnergyVAD()
    try:
        while not stop.is_set():
            now = time.monotonic()
            if now - last_check > 5 or reload_flag.is_set():
                last_check = now
                if not ve.always_on_enabled():
                    write_state(on=False, listening=False, paused="off")
                    break
                st = config_stamp()
                if stamp is not None and (st != stamp or reload_flag.is_set()):
                    wm = WakeModel()      # model updated: reload lazily on next speech
                    if proc:              # the microphone choice may have changed too
                        proc.terminate()
                        proc = None
                        vad = EnergyVAD()
                stamp = st
                reload_flag.clear()
                reason = ve.always_on_pause_reason() or ("screen locked" if screen_locked() else "") \
                    or ("microphone muted" if mic_muted() else "") \
                    or ("voice typing in use" if other_session_listening() else "")
                if reason != paused:
                    paused = reason
                    write_state(on=True, listening=not reason, paused=reason, model=wm.name)
                if reason and proc:
                    proc.terminate()
                    proc = None
                    vad = EnergyVAD()
                if not reason and proc is None:
                    from voice import store as vs
                    proc = subprocess.Popen(vs.record_cmd(RATE)[:-1] + ["--media-name=Obuntu Voice (wake word)", "-"],
                                            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
            if proc is None:
                stop.wait(1.0)
                continue
            buf = proc.stdout.read(CHUNK_BYTES) if proc.stdout else b""
            if not buf:
                proc = None
                stop.wait(1.0)
                continue
            seg = vad.feed(buf)
            if seg is not None and not other_session_listening():
                try:
                    segq.put_nowait((seg, wm))
                except _queue.Full:
                    print("voice-listen: busy, dropped a phrase", file=sys.stderr, flush=True)
    finally:
        if proc and proc.poll() is None:
            proc.terminate()
        write_state(on=ve.always_on_enabled(), listening=False, paused="stopped" if ve.always_on_enabled() else "off")
    return 0


def main() -> int:
    p = argparse.ArgumentParser()
    p.add_argument("--source")
    p.add_argument("--realtime", action="store_true")
    p.add_argument("--dry-run", action="store_true")
    p.add_argument("--json", action="store_true")
    a = p.parse_args()
    return run(a.source, a.realtime, a.dry_run, a.json)


if __name__ == "__main__":
    sys.exit(main())
