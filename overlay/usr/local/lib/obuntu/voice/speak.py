"""Spoken replies: local text to speech with clause-by-clause streaming (Experimental, off by default).

The assistant's answer is spoken while the language model is still writing it: the text is cut at clause
boundaries (". ", "? ", "; ", a long comma), each clause is synthesised as soon as it is complete and played
while the next one is being made, so the first words come out after the first clause instead of after the
whole answer. Everything runs on this computer: Kokoro-82M (Apache-2.0) through sherpa-onnx, which the voice
stack already uses for speech recognition, or Pokka Mini (bgub/pokka, Apache-2.0; Kyutai Mimi CC-BY-4.0) through
the pokka-tts runtime. No model, no runtime or no player means silence, never an error.

Talk-over: while a reply plays, `Speaker` can watch the echo-free microphone (voice/duplex.py) with the Silero
voice detector and stop at once when you start talking. Media ducking (voice/duck.py) turns other apps down
while it speaks. Both only when their settings are on.

Model: `obuntu-voice-models download pokka-mini-q8` (162 MB, pinned revision and sha256), then `obuntu-voice set
speak_replies on`. It is the default since 2026-12-23: on this project's test laptop (CPU, 4 threads, 16 assistant
sentences) it scored UTMOS22 4.10 against Kokoro's 3.88 (higher on 13 of 16), 0.5% WER against 7.1% (Kokoro skips
words its lexicon lacks) and first audio after 80 ms against 3.1 s. Kokoro (`kokoro-v1.0-int8`, 132 MB) still works.
"""
from __future__ import annotations

import os
import pathlib
import queue
import re
import shutil
import subprocess
import threading
import time
from typing import Any, Callable, Iterable

# Voices of Kokoro v1.0 for English (sherpa-onnx speaker ids 0..27: US and UK, female and male)
VOICES: dict[str, tuple[int, str]] = {
    "af_heart": (3, "Heart (US, female)"), "af_bella": (2, "Bella (US, female)"), "af_nicole": (6, "Nicole (US, female)"),
    "af_sarah": (9, "Sarah (US, female)"), "af_sky": (10, "Sky (US, female)"), "af_nova": (7, "Nova (US, female)"),
    "am_michael": (16, "Michael (US, male)"), "am_adam": (11, "Adam (US, male)"), "am_eric": (13, "Eric (US, male)"),
    "bf_emma": (21, "Emma (UK, female)"), "bf_alice": (20, "Alice (UK, female)"), "bf_lily": (23, "Lily (UK, female)"),
    "bm_george": (26, "George (UK, male)"), "bm_daniel": (24, "Daniel (UK, male)"), "bm_lewis": (27, "Lewis (UK, male)"),
}
DEFAULT_VOICE = "af_heart"
# Pokka Mini's English studio presets (voices/voices.json of the bundle; CC0-1.0 or CC-BY-4.0, credited there)
POKKA_VOICES: dict[str, str] = {
    "en-us-f": "US, female (Kyutai donation, CC0)", "en-us-f2": "US, female 2 (VCTK)", "en-us-m": "US, male (LibriSpeech)",
    "en-us-m2": "US/CA, male 2 (VCTK)", "en-gb-f": "UK, female (VCTK)", "en-gb-m": "UK, male (VCTK)",
    "en-gb-m2": "UK, male 2 (Voice-Zero, CC0)", "en-gb-m3": "UK, male 3 (Hi-Fi TTS)", "en-au-m": "Australian, male (VCTK)",
    "en-intl-f": "International, female (Kyutai donation, CC0)", "en-intl-m": "International, male (Kyutai donation, CC0)",
}
POKKA_DEFAULT_VOICE = "en-us-f"
# Languages Pokka Mini speaks (its bundle's voices/voices.json default_by_lang); others are spoken in English
POKKA_LANGS = ("en", "fr", "de", "es", "it", "pt", "ru", "ar", "zh", "ja", "ko", "hi", "cs", "uk", "fa")


def speech_language() -> str:
    """The language replies are spoken in: the voice setting `language` (auto = the system locale), as a base code
    Pokka Mini speaks, else English."""
    lang = ""
    try:
        from voice import store as vs
        lang = str(vs.get("language") or "auto")
    except Exception:  # noqa: BLE001
        pass
    if lang in ("", "auto"):
        try:
            from voice import models as vm
            lang = vm._system_languages()[0]
        except Exception:  # noqa: BLE001
            lang = "en"
    base = re.split(r"[_.@-]", lang)[0].lower()
    return base if base in POKKA_LANGS else "en"
FIRST_CLAUSE_MIN = 12          # chars: the first clause may be short (speed to first audio)
CLAUSE_MIN = 24                # later clauses are joined up to about this length for smoother speech
COMMA_MIN = 40                 # a comma ends a clause only after this many chars

_ABBREV = re.compile(r"(?:\b(?:mr|mrs|ms|dr|prof|st|vs|etc|e\.g|i\.e|approx|no)\.)$", re.I)


def clean_for_speech(text: str) -> str:
    """Markdown and symbols the voice should not read out."""
    t = re.sub(r"(?s)```.*?```", " ", text)
    t = re.sub(r"`([^`]*)`", r"\1", t)
    t = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", t)            # links: just the words
    t = re.sub(r"(?m)^\s{0,3}(?:#{1,6}|[-*+>]|\d+[.)])\s+", "", t)  # headings, bullets, numbering
    t = re.sub(r"[*_~|#]+", "", t)
    t = re.sub(r"https?://\S+", "a link", t)
    return re.sub(r"\s+", " ", t).strip()


def split_clauses(buf: str, final: bool = False, first: bool = True) -> tuple[list[str], str]:
    """Cut `buf` (the text so far) into complete clauses and the unfinished rest. With final=True the rest is flushed too.
    The first clause of a reply may be short so that speech starts early; later ones are joined up to a natural length."""
    out: list[str] = []
    start = 0
    n = len(buf)
    for i, c in enumerate(buf):
        if c not in ".!?;:\n," :
            continue
        if i + 1 >= n and not final:
            break                                           # cannot tell yet ("3." + "5"): wait for the next piece
        nxt = buf[i + 1] if i + 1 < n else " "
        if not (nxt.isspace() or nxt in "\"')"):
            continue                                        # "3.5", "a,b", "file.txt"
        clause = buf[start:i + 1].strip()
        if c == "." and (_ABBREV.search(clause) or buf[i + 1:].lstrip()[:1].islower()):
            continue                                        # "Dr." / "e.g." / "wait... and then"
        shortest = FIRST_CLAUSE_MIN if first and not out else 4
        if c == ",":
            shortest = FIRST_CLAUSE_MIN if first and not out else COMMA_MIN
        elif c in ";:\n":
            shortest = max(shortest, 8)
        if len(clause) >= shortest and re.search(r"\w", clause):
            out.append(clause)
            start = i + 1
    rest = buf[start:]
    if final and rest.strip():
        out.append(rest.strip())
        rest = ""
    return out, rest


# ------------------------------------------------------------------ synthesis and playback

def _kind(d: pathlib.Path) -> str:
    if (d / "model.int8.onnx").is_file() and (d / "voices.bin").is_file():
        return "kokoro"
    if (d / "model.safetensors").is_file() and (d / "tokenizer-v5.json").is_file() and (d / "voices/voices.json").is_file():
        return "pokka"
    return ""


def voices_for(d: pathlib.Path | None) -> dict[str, str]:
    """id -> label of the voices the installed speech model has (Kokoro's when none is installed)."""
    if d is not None and _kind(d) == "pokka":
        return dict(POKKA_VOICES)
    return {k: v[1] for k, v in VOICES.items()}


def default_voice(d: pathlib.Path | None) -> str:
    return POKKA_DEFAULT_VOICE if d is not None and _kind(d) == "pokka" else DEFAULT_VOICE


def find_model() -> pathlib.Path | None:
    """The speech model folder: $OBUNTU_TTS_DIR, else the one chosen in the model finder, else Pokka Mini, else Kokoro."""
    cands = []
    if os.environ.get("OBUNTU_TTS_DIR"):
        cands.append(pathlib.Path(os.environ["OBUNTU_TTS_DIR"]))
    try:
        from voice import models as vm
        for mid in (str(vm.load_config().get("speech") or ""), "pokka-mini-q8", "kokoro-v1.0-int8"):
            m = vm.find_model(mid) if mid else None
            p, _ = vm.installed_path(m) if m else (None, "")
            if p:
                cands.append(pathlib.Path(p))
    except Exception:  # noqa: BLE001
        pass
    return next((c for c in cands if _kind(c)), None)


class Synth:
    """Kokoro through sherpa-onnx, or Pokka Mini through pokka-tts (CPU). generate(text) -> (s16le mono bytes, rate)."""

    def __init__(self, model_dir: pathlib.Path, voice: str = DEFAULT_VOICE, speed: float = 1.0, threads: int = 4):
        d = str(model_dir)
        kind = _kind(model_dir)
        self.speed = max(0.6, min(1.5, float(speed or 1.0)))
        if kind == "pokka":
            # Rayon reads this once, when its pool starts: keep the same small share of the CPU as Kokoro
            os.environ.setdefault("RAYON_NUM_THREADS", str(threads))
            from pokka import PokkaTTS
            self.pokka = PokkaTTS.from_pretrained(d, backend="cpu")     # never the shared GPU
            self.lang = speech_language()
            # the English presets are choosable; another language uses the bundle's own voice for it
            self.voice = (voice if voice in POKKA_VOICES else POKKA_DEFAULT_VOICE) if self.lang == "en" else None
            self.kind, self.rate = kind, int(self.pokka.SAMPLE_RATE)
            return
        import sherpa_onnx as so
        if kind == "kokoro":
            m = so.OfflineTtsModelConfig(kokoro=so.OfflineTtsKokoroModelConfig(
                model=f"{d}/model.int8.onnx", voices=f"{d}/voices.bin", tokens=f"{d}/tokens.txt",
                data_dir=f"{d}/espeak-ng-data", dict_dir=f"{d}/dict", lexicon=f"{d}/lexicon-us-en.txt"), num_threads=threads, provider="cpu")
            self.sid = VOICES.get(voice, VOICES[DEFAULT_VOICE])[0]
        else:
            raise OSError("no speech model in " + d)
        self.tts = so.OfflineTts(so.OfflineTtsConfig(model=m))
        self.kind = kind
        self.rate = int(self.tts.sample_rate)

    # Pokka can fail to stop and repeat the clause (1 of 40 French clips over 10 seeds, 0 of 160 in en/de/es/it on the
    # test laptop; without a seed it is deterministic, so one bad clause always runs away). Normal speech took at most
    # 0.073 s per character, a runaway 0.11-0.12: past this bound, try up to three other seeds, then trim with a fade.
    POKKA_S_PER_CHAR, POKKA_SLACK_S = 0.09, 0.8

    def _pokka_bounded(self, text: str):
        import numpy as np
        cap = int((self.POKKA_S_PER_CHAR * len(text) + self.POKKA_SLACK_S) * self.rate)
        best = None
        for seed in (None, 2, 3, 5):
            kw = {} if seed is None else {"seed": seed}
            wav, _ = self.pokka.generate(text, lang=self.lang, voice=self.voice, **kw)
            wav = np.asarray(wav, dtype=np.float32).reshape(-1)
            if best is None or len(wav) < len(best):
                best = wav
            if len(best) <= cap:
                return best
        fade = min(len(best), cap, int(0.05 * self.rate))
        out = best[:cap].copy()
        if fade:
            out[-fade:] *= np.linspace(1.0, 0.0, fade, dtype=np.float32)
        return out

    def generate(self, text: str) -> tuple[bytes, int]:
        import numpy as np
        if self.kind == "pokka":      # speed: Pokka has no rate control; the setting applies to Kokoro only
            samples, rate = self._pokka_bounded(text), self.rate
        else:
            a = self.tts.generate(text, sid=self.sid, speed=self.speed)
            samples, rate = a.samples, int(a.sample_rate)
        pcm = (np.clip(np.asarray(samples, dtype=np.float32).reshape(-1), -1, 1) * 32767).astype("<i2").tobytes()
        return pcm, rate


class Player:
    """One `pw-play` process per reply, raw s16 mono on stdin; our own stream is tagged so media ducking leaves it alone."""

    def __init__(self, rate: int):
        exe = shutil.which("pw-play")
        if not exe:
            raise OSError("pw-play is not installed")
        self.proc = subprocess.Popen([exe, "--raw", "--format=s16", f"--rate={rate}", "--channels=1",
                                      "-P", "obuntu.assistant=1 media.role=Assistant", "-"],
                                     stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def write(self, pcm: bytes) -> bool:
        try:
            assert self.proc.stdin is not None
            self.proc.stdin.write(pcm)
            self.proc.stdin.flush()
            return True
        except (OSError, ValueError, AssertionError):
            return False

    def finish(self) -> None:
        try:
            if self.proc.stdin:
                self.proc.stdin.close()
            self.proc.wait(timeout=30)
        except (OSError, subprocess.TimeoutExpired):
            self.kill()

    def kill(self) -> None:
        try:
            self.proc.kill()
            self.proc.wait(timeout=2)
        except (OSError, subprocess.TimeoutExpired):
            pass


def speaking_flag_path() -> pathlib.Path:
    return pathlib.Path(os.environ.get("XDG_RUNTIME_DIR") or "/tmp") / "obuntu/voice-speaking.json"


def _set_speaking_flag(on: bool) -> None:
    """The HUD's corner indicator watches this file (DictateHud.qml)."""
    p = speaking_flag_path()
    try:
        p.parent.mkdir(parents=True, exist_ok=True)
        tmp = p.with_name(f".speaking.{os.getpid()}.tmp")
        tmp.write_text('{"speaking": true}' if on else '{"speaking": false}')
        os.replace(tmp, p)
    except OSError:
        pass


class Stream:
    """One spoken reply. feed(delta) as the model writes, then finish(full_text)."""

    def __init__(self, sp: "Speaker"):
        self.sp = sp
        self.buf = ""
        self.fed = False
        self.first = True
        self.texts: "queue.Queue[str | None]" = queue.Queue()
        self.t_first_text = None
        self.t_first_audio = None
        self.t0 = time.monotonic()
        self.player: Player | None = None
        self.done = threading.Event()
        self.worker = threading.Thread(target=self._work, daemon=True)
        self.worker.start()

    def feed(self, delta: str) -> None:
        if self.sp.stopped.is_set() or not delta:
            return
        self.fed = True
        self.buf += delta
        clauses, self.buf = split_clauses(self.buf, final=False, first=self.first)
        for c in clauses:
            self._emit(c)

    def _emit(self, clause: str) -> None:
        c = clean_for_speech(clause)
        if c and re.search(r"\w", c):
            self.first = False
            if self.t_first_text is None:
                self.t_first_text = time.monotonic() - self.t0
            self.texts.put(c)

    def finish(self, full_text: str = "") -> None:
        """No more text. If nothing was streamed (a model that cannot stream) the full answer is spoken now."""
        if not self.fed and full_text:
            self.buf = full_text
        for c in split_clauses(self.buf, final=True, first=self.first)[0]:
            self._emit(c)
        self.buf = ""
        self.texts.put(None)

    def wait(self, timeout: float = 120.0) -> bool:
        return self.done.wait(timeout)

    # synthesis and playback in one worker, pipelined: clause N+1 is made while clause N plays (the player buffers)
    def _work(self) -> None:
        sp = self.sp
        try:
            while not sp.stopped.is_set():
                c = self.texts.get()
                if c is None:
                    break
                pcm, rate = sp.synth.generate(c)
                if sp.stopped.is_set():
                    break
                if self.player is None:
                    self.player = sp.player_factory(rate)
                    self.t_first_audio = time.monotonic() - self.t0
                    sp._started()
                if not self.player.write(pcm):
                    break
        except Exception:  # noqa: BLE001
            pass
        finally:
            p = self.player
            if p is not None:
                if sp.stopped.is_set():
                    p.kill()
                else:
                    p.finish()
            sp._ended(self)
            self.done.set()


class Speaker:
    """Speaks replies. Build with Speaker.from_settings() (None when speech is off or not installed)."""

    def __init__(self, synth: Any, player_factory: Callable[[int], Any] = Player, ducker: Any = None, watcher: Any = None):
        self.synth, self.player_factory, self.ducker, self.watcher = synth, player_factory, ducker, watcher
        self.stopped = threading.Event()
        self._lock = threading.Lock()
        self._active: list[Stream] = []

    @classmethod
    def from_settings(cls) -> "Speaker | None":
        """The speaker for the current settings. The model stays loaded between replies (~0.6 GB); None when spoken
        replies are off, no voice is installed or its runtime (sherpa-onnx, pokka-tts) is missing."""
        global _CACHE
        try:
            from voice import store as vs
            if not vs.get("speak_replies"):
                return None
            d = find_model()
            if d is None:
                return None
            key = (str(d), vs.get("speak_voice") or default_voice(d), float(vs.get("speak_speed") or 1.0))
            if _CACHE is None or _CACHE[0] != key:
                _CACHE = (key, Synth(d, key[1], key[2]))
            synth = _CACHE[1]
        except Exception:  # noqa: BLE001
            return None
        ducker = None
        try:
            from voice import duck
            ducker = duck.Ducker.from_settings()
        except Exception:  # noqa: BLE001
            pass
        sp = cls(synth, Player, ducker, BargeIn.from_settings())
        _CURRENT.append(sp)
        del _CURRENT[:-3]
        return sp

    def stream(self) -> Stream:
        with self._lock:
            self.stopped.clear()
            s = Stream(self)
            self._active.append(s)
            return s

    def say(self, text: str) -> Stream:
        s = self.stream()
        s.finish(text)
        return s

    def stop(self) -> None:
        """Stop speaking at once (you started talking, or pressed stop)."""
        self.stopped.set()
        for s in list(self._active):
            s.texts.put(None)
            if s.player is not None:
                s.player.kill()

    def _started(self) -> None:
        _set_speaking_flag(True)
        if self.ducker is not None:
            try:
                self.ducker.duck()
            except Exception:  # noqa: BLE001
                pass
        if self.watcher is not None:
            self.watcher.start(self.stop)

    def _ended(self, s: Stream) -> None:
        with self._lock:
            if s in self._active:
                self._active.remove(s)
            idle = not self._active
        if idle:
            _set_speaking_flag(False)
            if self.watcher is not None:
                self.watcher.stop()
            if self.ducker is not None:
                try:
                    self.ducker.restore()
                except Exception:  # noqa: BLE001
                    pass


class BargeIn:
    """While a reply plays, listen on the ECHO-FREE microphone and call `on_speech` when you start talking.
    Only when talk_over is on, the echo-free mic exists and the Silero model is installed (else there is no
    reliable way to tell your voice from its echo, so it never interrupts by guessing)."""

    def __init__(self, vad: Any, source_cmd: list[str]):
        self.vad, self.cmd = vad, source_cmd
        self._proc: subprocess.Popen[bytes] | None = None
        self._stop = threading.Event()

    @classmethod
    def from_settings(cls) -> "BargeIn | None":
        try:
            from voice import duplex, store as vs, turn
            if not vs.get("talk_over") or duplex.record_target() is None:
                return None
            d = turn.find_models()
            if d is None:
                return None
            return cls(turn.SileroVAD(d / "silero_vad.onnx"), vs.record_cmd(16000))
        except Exception:  # noqa: BLE001
            return None

    def start(self, on_speech: Callable[[], None]) -> None:
        self._stop.clear()
        threading.Thread(target=self._run, args=(on_speech,), daemon=True).start()

    def stop(self) -> None:
        self._stop.set()
        p = self._proc
        if p is not None and p.poll() is None:
            p.terminate()

    def _run(self, on_speech: Callable[[], None]) -> None:
        import numpy as np
        try:
            self.vad.reset()
            self._proc = subprocess.Popen(self.cmd, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
            assert self._proc.stdout is not None
            loud = 0
            carry = np.zeros(0, dtype=np.float32)
            while not self._stop.is_set():
                buf = self._proc.stdout.read(1024)
                if not buf:
                    break
                carry = np.concatenate([carry, np.frombuffer(buf[: len(buf) // 2 * 2], dtype="<i2").astype(np.float32) / 32768.0])
                while carry.size >= 512:
                    frame, carry = carry[:512], carry[512:]
                    loud = loud + 1 if self.vad.prob(frame) >= 0.7 else 0
                    if loud >= 10:                                    # ~0.3 s of speech: it is you, not an echo blip
                        on_speech()
                        return
        except Exception:  # noqa: BLE001
            pass
        finally:
            p = self._proc
            if p is not None and p.poll() is None:
                p.terminate()


_CACHE: "tuple[tuple, Synth] | None" = None
_CURRENT: list["Speaker"] = []


def warm() -> None:
    """Load the voice in the background (call when a voice session starts, so the first reply is not delayed)."""
    threading.Thread(target=Speaker.from_settings, daemon=True).start()


def stop_all() -> None:
    """Stop anything being spoken (a new voice session started, or you pressed stop)."""
    for sp in list(_CURRENT):
        sp.stop()


def speak_text(text: str) -> bool:
    """Speak one piece of text now (obuntu-voice say). False when speech is off / not installed."""
    sp = Speaker.from_settings()
    if sp is None:
        return False
    s = sp.say(clean_for_speech(text))
    s.wait()
    return True


def stream_from_settings() -> tuple["Speaker | None", "Stream | None"]:
    sp = Speaker.from_settings()
    return (sp, sp.stream()) if sp else (None, None)
