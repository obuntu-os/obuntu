#!/usr/bin/env python3
"""Obuntu dictation service: keeps Whisper loaded so Alt+Space starts instantly.

Started on demand by `obuntu-dictate` (systemd --user obuntu-dictate.service, or
directly). Listens on $XDG_RUNTIME_DIR/obuntu/dictate.sock for one-line commands:
    start | stop | toggle | cancel | status | quit
and writes the HUD state the shell's recording pill shows to
$XDG_RUNTIME_DIR/obuntu/dictate-hud.json:
    {"state": "loading|listening|finishing|done|error|idle", "level": 0..1,
     "levels": [...], "seconds": n, "text": "...", "app": "...", "target": "field|clipboard",
     "device": "cuda|cpu", "message": "..."}

- Recording starts the moment you press the key, even while the model is still
  loading, so no words are lost.
- Speech is committed phrase by phrase at pauses, so long dictation stays fast
  (the old live mode re-transcribed the whole recording every second).
- GPU on mains power, CPU on battery (CUDA keeps the NVIDIA GPU awake).
- Exits after IDLE_EXIT seconds unused, freeing the model and letting the GPU sleep.
"""
from __future__ import annotations

import array
import json
import math
import os
import pathlib
import signal
import socket
import subprocess
import sys
import threading
import time

sys.path.insert(0, "/usr/local/lib/obuntu")
import dictate_live as dl  # noqa: E402  (focus detection, voice edits, typing)

RUNTIME = pathlib.Path(os.environ.get("XDG_RUNTIME_DIR", "/tmp")) / "obuntu"
SOCK = RUNTIME / "dictate.sock"
HUD = RUNTIME / "dictate-hud.json"
IDLE_EXIT = int(os.environ.get("OBUNTU_DICTATE_IDLE_EXIT", "300"))
# Testing: transcribe and show the pill, but never type or touch the clipboard
DRY_RUN = os.environ.get("OBUNTU_DICTATE_DRY_RUN") == "1"
MAX_SEC = 300
RATE = 16000
CHUNK = 1600                 # 100 ms of s16 mono
PAUSE_COMMIT = 0.7           # seconds of silence that ends a phrase
PREVIEW_EVERY = 0.9          # seconds between previews of the current phrase


def on_ac_power() -> bool:
    supplies = list(pathlib.Path("/sys/class/power_supply").glob("*"))
    mains = [p for p in supplies if (p / "type").exists() and (p / "type").read_text().strip() == "Mains"]
    if not mains:
        return True          # desktops: no battery
    return any((p / "online").exists() and (p / "online").read_text().strip() == "1" for p in mains)


class Hud:
    def __init__(self):
        self.state = {"state": "idle", "level": 0.0, "levels": [], "seconds": 0, "text": "",
                      "app": "", "target": "", "device": "", "message": ""}
        self.lock = threading.Lock()
        self.last_write = 0.0

    def set(self, force: bool = False, **kw):
        with self.lock:
            self.state.update(kw)
            now = time.monotonic()
            if not force and now - self.last_write < 0.06:
                return
            self.last_write = now
            data = json.dumps(self.state)
        try:
            RUNTIME.mkdir(parents=True, exist_ok=True)
            tmp = HUD.with_suffix(".tmp")
            tmp.write_text(data)
            os.replace(tmp, HUD)
        except OSError:
            pass


class Dictation:
    def __init__(self):
        self.hud = Hud()
        self.model = None
        self.device = ""
        self.model_ready = threading.Event()
        self.model_error = ""
        self.session: Session | None = None
        self.last_used = time.monotonic()
        self.lock = threading.Lock()
        threading.Thread(target=self._load, daemon=True).start()

    def _load(self):
        name = dl.get_model_name()
        want = "auto" if on_ac_power() else "cpu"
        try:
            from whisper_io import load_model  # type: ignore
            self.model, dev = load_model(name, log=lambda m: print(m, file=sys.stderr), device=want)
            self.device = "cuda" if "cuda" in str(dev) else "cpu"
        except Exception as e:  # noqa: BLE001
            self.model_error = str(e)
            print(f"dictate_daemon: model load failed: {e}", file=sys.stderr)
        self.model_ready.set()

    def transcribe(self, pcm: bytes, vocab: str) -> str:
        self.model_ready.wait()
        if self.model is None or len(pcm) < RATE // 2 * 2:
            return ""
        from whisper_io import _run  # type: ignore
        import numpy as np
        audio = np.frombuffer(pcm, dtype=np.int16).astype(np.float32) / 32768.0
        try:
            return _run(self.model, audio, vocab)
        except Exception as e:  # noqa: BLE001
            print(f"dictate_daemon: transcribe failed: {e}", file=sys.stderr)
            return ""

    # ---- commands ----
    def start(self) -> str:
        with self.lock:
            if self.session and self.session.alive():
                return "already listening"
            self.last_used = time.monotonic()
            self.session = Session(self)
            self.session.begin()
            return "listening" if self.session.alive() else "failed"

    def stop(self, cancel: bool = False) -> str:
        with self.lock:
            s = self.session
        if not s or not s.alive():
            return "not listening"
        s.finish(cancel=cancel)
        return "cancelled" if cancel else "finishing"

    def toggle(self) -> str:
        with self.lock:
            busy = self.session and self.session.alive()
        return self.stop() if busy else self.start()

    def status(self) -> str:
        return json.dumps({"listening": bool(self.session and self.session.alive()),
                           "model_ready": self.model_ready.is_set() and self.model is not None,
                           "device": self.device, "error": self.model_error})


class Session:
    def __init__(self, d: Dictation):
        self.d = d
        self.hud = d.hud
        self.stop_ev = threading.Event()
        self.cancel = False
        self.proc: subprocess.Popen | None = None
        self.done = threading.Event()
        self.typed = ""            # everything typed so far this session
        self.committed = ""        # text of finished phrases
        self.phrase = bytearray()  # audio of the phrase in progress
        self.phrase_text = ""      # what's typed for that phrase so far
        self.levels: list[float] = []

    def alive(self) -> bool:
        return not self.done.is_set()

    def begin(self):
        self.focus = dl.detect_focused_input()
        if self.focus.get("password"):
            self.hud.set(force=True, state="error", message="Won't dictate into a password field", text="")
            self.done.set()
            threading.Timer(2.5, lambda: self.hud.set(force=True, state="idle")).start()
            return
        self.editable = bool(self.focus.get("editable"))
        self.vocab = dl.get_vocab_prompt(self.focus.get("context_tail", ""))
        try:
            self.proc = subprocess.Popen(["pw-record", "--format=s16", f"--rate={RATE}", "--channels=1", "-"],
                                         stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        except OSError as e:
            self.hud.set(force=True, state="error", message=f"Microphone unavailable: {e}")
            self.done.set()
            return
        loading = not self.d.model_ready.is_set()
        self.hud.set(force=True, state="loading" if loading else "listening", text="", seconds=0,
                     app=self.focus.get("app", ""), target="field" if self.editable else "clipboard",
                     device=self.d.device, message="Loading voice model…" if loading else "", levels=[], level=0.0)
        dl.write_live_state(True, "daemon", self.focus.get("app", ""), 0)   # top bar dot
        threading.Thread(target=self._run, daemon=True).start()

    def finish(self, cancel: bool = False):
        self.cancel = cancel
        self.stop_ev.set()

    # ---- the session loop ----
    def _type_phrase(self, new_text: str):
        """Replace the current phrase's typed text with new_text (live correction)."""
        if not self.editable or DRY_RUN:
            self.phrase_text = new_text
            return
        bs, suffix = dl.compute_text_diff(self.phrase_text, new_text)
        if bs or suffix:
            dl.emit_diff_wtype(bs, suffix)
        self.phrase_text = new_text

    def _commit_phrase(self):
        if len(self.phrase) >= RATE // 2 * 2:
            text = dl.apply_voice_edits(self.d.transcribe(bytes(self.phrase), self.vocab + " " + self.committed[-200:]))
            if text:
                sep = "" if not self.committed or text.startswith((",", ".", "!", "?", "\n")) or self.committed.endswith("\n") else " "
                self._type_phrase(sep + text)
                self.committed += sep + text
            else:
                self._type_phrase("")
        self.phrase = bytearray()
        self.phrase_text = ""
        self.hud.set(text=self.committed[-120:])

    def _run(self):
        t0 = time.monotonic()
        ambient: list[float] = []
        last_voice = 0.0
        heard = False
        last_preview = 0.0
        assert self.proc and self.proc.stdout
        try:
            while not self.stop_ev.is_set() and time.monotonic() - t0 < MAX_SEC:
                buf = self.proc.stdout.read(CHUNK * 2)
                if not buf:
                    break
                samples = array.array("h")
                samples.frombytes(buf[: len(buf) // 2 * 2])
                rms = math.sqrt(sum(s * s for s in samples) / max(1, len(samples)))
                if len(ambient) < 5:
                    ambient.append(rms)
                floor = max(220.0, (sum(ambient) / len(ambient)) * 2.2)
                level = min(1.0, math.log10(1 + rms / 30) / 3)
                self.levels = (self.levels + [round(level, 3)])[-28:]
                now = time.monotonic()
                speaking = rms >= floor
                if speaking:
                    last_voice, heard = now, True
                if heard:
                    self.phrase += buf
                ready = self.d.model_ready.is_set()
                self.hud.set(state="listening" if ready else "loading", level=level, levels=self.levels,
                             seconds=int(now - t0), device=self.d.device,
                             message="" if ready else "Loading voice model… keep talking")
                if not ready or not self.phrase:
                    continue
                if now - last_voice >= PAUSE_COMMIT and not speaking:
                    self._commit_phrase()
                    heard = False
                elif now - last_preview >= PREVIEW_EVERY and len(self.phrase) > RATE:
                    last_preview = now
                    preview = dl.apply_voice_edits(self.d.transcribe(bytes(self.phrase), self.vocab + " " + self.committed[-200:]))
                    sep = "" if not self.committed else " "
                    self._type_phrase((sep + preview) if preview else "")
                    self.hud.set(text=(self.committed + (sep + preview if preview else ""))[-120:])
        finally:
            if self.proc.poll() is None:
                self.proc.terminate()
                try:
                    self.proc.wait(timeout=1)
                except subprocess.TimeoutExpired:
                    self.proc.kill()
        if self.cancel:
            self._type_phrase("")       # remove the unfinished phrase
            self.hud.set(force=True, state="done", message="Cancelled", level=0.0)
        else:
            self.hud.set(force=True, state="finishing", message="Finishing…", level=0.0)
            if self.phrase:
                self._commit_phrase()
            if self.committed and not DRY_RUN:
                subprocess.run(["wl-copy"], input=self.committed, text=True,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            msg = ("Test run: nothing typed" if DRY_RUN else f"Typed {len(self.committed)} characters" if self.editable else "Copied to clipboard") if self.committed \
                else ("Didn't catch any speech. Check the microphone level" if self.d.model is not None
                      else "Voice typing isn't installed yet")
            self.hud.set(force=True, state="done" if self.committed or self.d.model else "error",
                         message=msg, text=self.committed[-120:])
        dl.write_live_state(False, "idle", "", len(self.committed))
        self.d.last_used = time.monotonic()
        self.done.set()
        threading.Timer(2.2, lambda: (not (self.d.session and self.d.session.alive())) and self.hud.set(force=True, state="idle")).start()


def serve():
    RUNTIME.mkdir(parents=True, exist_ok=True)
    try:
        SOCK.unlink()
    except FileNotFoundError:
        pass
    srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    srv.bind(str(SOCK))
    os.chmod(SOCK, 0o600)
    srv.listen(4)
    srv.settimeout(5)
    d = Dictation()
    running = True

    def bye(*_a):
        nonlocal running
        running = False
    signal.signal(signal.SIGTERM, bye)
    signal.signal(signal.SIGINT, bye)

    while running:
        try:
            conn, _ = srv.accept()
        except socket.timeout:
            idle = not (d.session and d.session.alive())
            if idle and time.monotonic() - d.last_used > IDLE_EXIT:
                break
            continue
        except OSError:
            break
        with conn:
            conn.settimeout(2)
            try:
                cmd = conn.recv(64).decode(errors="ignore").strip()
            except OSError:
                continue
            reply = {"start": d.start, "stop": d.stop, "toggle": d.toggle, "status": d.status,
                     "cancel": lambda: d.stop(cancel=True)}.get(cmd)
            if cmd == "quit":
                conn.sendall(b"bye\n")
                break
            try:
                conn.sendall(((reply() if reply else f"unknown command: {cmd}") + "\n").encode())
            except OSError:
                pass
    if d.session and d.session.alive():
        d.session.finish()
        d.session.done.wait(10)
    try:
        SOCK.unlink()
    except FileNotFoundError:
        pass
    d.hud.set(force=True, state="idle")


if __name__ == "__main__":
    serve()
