"""Obuntu Voice data: settings schema, transcription history, custom dictionary, microphones.

Everything here is local and is what the AI Hub's Voice page reads and writes
through `obuntu-voice ... --json`:

  settings   ~/.config/obuntu/voice.json  (shared file: the model finder owns
             "dictation" / "cleanup" / "assistant" / "language"; we never drop keys)
  dictionary ~/.config/obuntu/voice.json  key "dictionary" (list of words/phrases;
             the old ~/.config/obuntu/dictation-vocab.txt is still read)
  history    ~/.local/share/obuntu/voice/history.jsonl (0600), one JSON per line,
             pruned to "history_days" (default 30) and at most HISTORY_MAX entries;
             turn it off with "history": false.
"""
from __future__ import annotations

import json
import math
import os
import pathlib
import re
import shutil
import subprocess
import threading
import time
import uuid

CONFIG = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", str(pathlib.Path.home() / ".config"))) / "obuntu/voice.json"
LEGACY_VOCAB = CONFIG.parent / "dictation-vocab.txt"
DATA = pathlib.Path(os.environ.get("XDG_DATA_HOME", str(pathlib.Path.home() / ".local/share"))) / "obuntu/voice"
HISTORY = DATA / "history.jsonl"
HISTORY_MAX = 5000
_lock = threading.Lock()

PRESETS = {
    # id: (label, style line given to the cleanup model; None = no model cleanup)
    "default": ("Clean", ""),
    "casual": ("Casual", "Tone: casual and friendly; keep contractions and informal wording."),
    "formal": ("Formal", "Tone: formal and professional; full sentences, no slang."),
    "email": ("Email", "Format as an email body with short paragraphs; keep the speaker's greeting and sign-off."),
    "notes": ("Notes", "Format as concise bullet points when the speaker lists several things."),
    "code": ("Developer", "Keep code identifiers, commands, file names and symbols exactly; don't add prose."),
    "light": ("Light", None),      # filler words and stutters only (rules), no model
    "raw": ("Raw", None),          # exactly what was heard
}

# key: (type, default, allowed values or None, description)
SCHEMA = {
    "always_on": ("bool", None, None, "Hands-free: listen for \"Hey Obuntu\" (default: on once voice models are set up)"),
    "on_battery": ("enum", "pause-low", ["run", "pause", "pause-low"], "Hands-free on battery: keep running, pause, or pause below 30% / in power saver"),
    "cleanup_enabled": ("bool", True, None, "Clean up dictation (filler words, grammar) before typing"),
    "cleanup_preset": ("enum", "default", list(PRESETS), "How dictation is cleaned up"),
    "cleanup_timeout": ("float", 3.0, None, "Type the raw words when cleanup takes longer than this (seconds)"),
    "llm_idle_seconds": ("int", 180, None, "Unload the local voice cleanup/assistant model after this many idle seconds to free GPU memory (0 = keep until voice service stops)"),
    "cleanup_share_assistant": ("bool", False, None, "Reuse an already-running local voice assistant model for dictation cleanup instead of loading a second model"),
    "language": ("str", "auto", None, "Spoken language: auto, or a code like en, de, fr"),
    "mic": ("str", "default", None, "Microphone (PipeWire node name) or default"),
    "insert_mode": ("enum", "type", ["type", "paste"], "Put text in the field by typing it, or by pasting (faster for long text)"),
    "restore_clipboard": ("bool", True, None, "After pasting, put back what was on the clipboard"),
    "hotkey_mode": ("enum", "auto", ["auto", "toggle", "hold"], "Alt+Space: tap to start/stop, hold to talk, or both (auto)"),
    "history": ("bool", True, None, "Keep a history of what you said"),
    "history_days": ("int", 30, None, "Delete history older than this many days (0 = keep)"),
    "grace_seconds": ("float", 1.2, None, "Seconds to say \"type it instead\" before an unsure command runs"),
    "assistant_enabled": ("bool", True, None, "Let voice requests control the computer and answer questions"),
    "wake_model": ("str", "", None, "Speech model for hands-free wake listening (CPU); empty = automatic"),
    "speaker_id": ("bool", True, None, "Recognise who is speaking and answer them their way (needs enrolled voices)"),
    "sound_feedback": ("bool", False, None, "Play a short sound when listening starts and stops"),
    "turn_detection": ("enum", "auto", ["auto", "off"], "Know when you have finished speaking (waits through a pause mid-sentence, answers fast at the end); needs the turn models, otherwise a fixed pause"),
    "talk_over": ("bool", False, None, "Talk over the assistant: cancel its own voice from the microphone so you can interrupt it (needs obuntu-voice-duplex on)"),
    "duck_media": ("bool", False, None, "Turn other apps' sound down while the assistant listens or speaks, then put it back exactly"),
    "corner_effect": ("bool", True, None, "A thin monochrome line in the screen corner while Obuntu listens, thinks or speaks (click-through, hidden on the lock screen)"),
    "speak_replies": ("bool", False, None, "Speak the assistant's replies aloud (local text to speech)"),
    "speak_voice": ("str", "", None, "Voice for spoken replies (empty = the default of the installed speech model)"),
    "speak_speed": ("float", 1.0, None, "Speed of spoken replies (0.7 slow .. 1.4 fast)"),
    "openwhispr_autostart": ("bool", True, None, "Start OpenWhispr hidden in the tray at login when it's installed (its own Ctrl+Super shortcuts need it running)"),
}


# ---------------------------------------------------------------- config file
def load() -> dict:
    try:
        d = json.loads(CONFIG.read_text())
        return d if isinstance(d, dict) else {}
    except (OSError, ValueError):
        return {}


def _save(data: dict) -> None:
    CONFIG.parent.mkdir(parents=True, exist_ok=True)
    tmp = CONFIG.with_name(f".voice.json.{os.getpid()}.tmp")
    tmp.write_text(json.dumps(data, indent=2) + "\n")
    os.replace(tmp, CONFIG)


def update(**keys) -> dict:
    """Change some keys, keeping every other key (re-read right before writing)."""
    with _lock:
        data = load()
        data.update(keys)
        _save(data)
        return data


def get(key: str):
    v = load().get(key)
    if v is None and key in SCHEMA:
        return SCHEMA[key][1]
    return v


def parse_value(key: str, value: str):
    if key not in SCHEMA:
        raise KeyError(f"unknown setting {key!r} (known: {', '.join(SCHEMA)})")
    typ, _, allowed, _ = SCHEMA[key]
    v = value.strip()
    if typ == "bool":
        if v.lower() in ("1", "true", "on", "yes"):
            out = True
        elif v.lower() in ("0", "false", "off", "no"):
            out = False
        elif v.lower() in ("auto", "default", "null") and key == "always_on":
            out = None
        else:
            raise ValueError(f"{key} takes on/off")
    elif typ == "int":
        out = int(v)
        if out < 0:
            raise ValueError(f"{key} can't be negative")
    elif typ == "float":
        out = float(v)
        if not 0 <= out <= 120:
            raise ValueError(f"{key} must be between 0 and 120")
    else:
        out = v
        if typ == "str" and len(out) > 200:
            raise ValueError("too long")
    if allowed and out not in allowed:
        raise ValueError(f"{key} must be one of: {', '.join(allowed)}")
    if key == "language" and not re.fullmatch(r"auto|[a-z]{2,3}(?:-[A-Za-z]{2,4})?", out):
        raise ValueError("language must be auto or a code like en, de, pt-BR")
    return out


def settings_view() -> dict:
    data = load()
    out = {}
    for k, (typ, default, allowed, desc) in SCHEMA.items():
        out[k] = {"value": data.get(k, default), "default": default, "type": typ, "choices": allowed,
                  "description": desc, "set": k in data}
    out["cleanup_preset"]["labels"] = {k: v[0] for k, v in PRESETS.items()}
    return out


# ---------------------------------------------------------------- dictionary
def dictionary() -> list[str]:
    words = [w for w in (load().get("dictionary") or []) if isinstance(w, str) and w.strip()]
    try:
        for line in LEGACY_VOCAB.read_text().splitlines():
            for w in line.split(","):
                if w.strip() and w.strip() not in words:
                    words.append(w.strip())
    except OSError:
        pass
    return words


def dictionary_add(words: list[str]) -> list[str]:
    with _lock:
        data = load()
        cur = [w for w in (data.get("dictionary") or []) if isinstance(w, str)]
        for w in words:
            w = " ".join(w.split())[:80]
            if w and w.lower() not in (c.lower() for c in cur):
                cur.append(w)
        data["dictionary"] = cur[:500]
        _save(data)
    return dictionary()


def dictionary_remove(words: list[str]) -> list[str]:
    low = {w.strip().lower() for w in words}
    with _lock:
        data = load()
        data["dictionary"] = [w for w in (data.get("dictionary") or []) if isinstance(w, str) and w.lower() not in low]
        _save(data)
    if LEGACY_VOCAB.exists():
        try:
            kept = [l for l in LEGACY_VOCAB.read_text().splitlines() if l.strip().lower() not in low]
            LEGACY_VOCAB.write_text("\n".join(kept) + ("\n" if kept else ""))
        except OSError:
            pass
    return dictionary()


def vocab_prompt(extra: str = "", person: list[str] | tuple = ()) -> str:
    """Whisper initial prompt: built-in names + the speaker's own words (voice profile) + the
    user's dictionary (+ text before the caret)."""
    base = "Obuntu, Ubuntu, Hyprland, Quickshell, Wayland, Thunar, Foot, Brave, Tailscale, Btrfs, Snapper, Ollama, Claude, Codex, Gemini, GitHub."
    words = [w for w in person if isinstance(w, str) and w.strip()][:40]
    words += [w for w in dictionary() if w not in words]
    if words:
        base += " " + ", ".join(words[:80]) + "."
    if extra:
        base += " " + " ".join(extra.split())[-160:]
    return base


# ---------------------------------------------------------------- history
def history_enabled() -> bool:
    return bool(get("history"))


def history_add(entry: dict) -> str | None:
    """Append one result. Returns its id (None when history is off)."""
    if not history_enabled():
        return None
    e = {"id": uuid.uuid4().hex[:12], "ts": time.time(), **entry}
    with _lock:
        DATA.mkdir(parents=True, exist_ok=True)
        fd = os.open(HISTORY, os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
        with os.fdopen(fd, "a") as f:
            f.write(json.dumps(e, ensure_ascii=False) + "\n")
    if HISTORY.stat().st_size > 2_000_000 or time.time() % 50 < 1:
        prune()
    return e["id"]


def _read() -> list[dict]:
    out = []
    try:
        with HISTORY.open() as f:
            for line in f:
                try:
                    out.append(json.loads(line))
                except ValueError:
                    pass
    except OSError:
        pass
    return out


def _write(entries: list[dict]) -> None:
    DATA.mkdir(parents=True, exist_ok=True)
    tmp = HISTORY.with_suffix(".tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w") as f:
        for e in entries:
            f.write(json.dumps(e, ensure_ascii=False) + "\n")
    os.replace(tmp, HISTORY)


def prune() -> int:
    days = int(get("history_days") or 0)
    with _lock:
        entries = _read()
        keep = [e for e in entries if not days or e.get("ts", 0) >= time.time() - days * 86400][-HISTORY_MAX:]
        if len(keep) != len(entries):
            _write(keep)
        return len(entries) - len(keep)


def history(search: str = "", limit: int = 200, kind: str = "") -> list[dict]:
    prune()
    q = search.lower().strip()
    items = [e for e in _read() if (not q or q in (e.get("text", "") + " " + e.get("raw", "")).lower())
             and (not kind or e.get("kind") == kind)]
    return list(reversed(items))[:limit]


def history_get(eid: str) -> dict | None:
    return next((e for e in _read() if e.get("id") == eid), None)


def history_update(eid: str, **changes) -> dict | None:
    with _lock:
        entries = _read()
        hit = None
        for e in entries:
            if e.get("id") == eid:
                e.update(changes)
                hit = e
        if hit:
            _write(entries)
        return hit


def history_delete(ids: list[str]) -> int:
    with _lock:
        entries = _read()
        keep = [e for e in entries if e.get("id") not in set(ids)]
        _write(keep)
        return len(entries) - len(keep)


def history_clear() -> int:
    with _lock:
        n = len(_read())
        try:
            HISTORY.unlink()
        except FileNotFoundError:
            pass
        return n


# ---------------------------------------------------------------- microphones
def mics() -> list[dict]:
    """PipeWire capture devices (no audio is read)."""
    out = []
    default = ""
    try:
        r = subprocess.run(["pw-dump"], capture_output=True, text=True, timeout=5)
        objs = json.loads(r.stdout or "[]")
    except (OSError, ValueError, subprocess.TimeoutExpired):
        objs = []
    for o in objs:
        if o.get("type") == "PipeWire:Interface:Metadata" and (o.get("props") or {}).get("metadata.name") == "default":
            for m in o.get("metadata") or []:
                if m.get("key") == "default.audio.source":
                    v = m.get("value")
                    default = (v or {}).get("name", "") if isinstance(v, dict) else ""
    chosen = get("mic") or "default"
    for o in objs:
        p = ((o.get("info") or {}).get("props") or {})
        if o.get("type") != "PipeWire:Interface:Node" or p.get("media.class") != "Audio/Source":
            continue
        name = p.get("node.name", "")
        out.append({"id": name, "name": p.get("node.description") or p.get("node.nick") or name,
                    "default": name == default, "selected": name == chosen or (chosen == "default" and name == default),
                    "monitor": ".monitor" in name})
    return out


def record_cmd(rate: int = 16000) -> list[str]:
    """pw-record command for the chosen microphone."""
    cmd = ["pw-record", "--format=s16", f"--rate={rate}", "--channels=1"]
    m = get("mic") or "default"
    if get("talk_over"):                                  # echo-cancelled microphone (voice/duplex.py), only if it exists
        try:
            from voice import duplex
            m = duplex.record_target() or m
        except Exception:  # noqa: BLE001
            pass
    if m != "default":
        cmd.append(f"--target={m}")
    return cmd + ["-"]


def mic_test(seconds: float = 3.0, source_wav: str | None = None) -> dict:
    """Level test: listens for a few seconds and reports loudness. Nothing is saved or transcribed.
    OBUNTU_VOICE_MIC_TEST_WAV (or source_wav) feeds a file instead of the microphone (tests)."""
    import array
    source_wav = source_wav or os.environ.get("OBUNTU_VOICE_MIC_TEST_WAV")
    rate, chunk = 16000, 1600
    if source_wav:
        import wave
        with wave.open(source_wav) as w:
            raw = w.readframes(min(w.getnframes(), int(seconds * w.getframerate())))
            rate = w.getframerate()
            chunk = rate // 10
        stream = [raw[i:i + chunk * 2] for i in range(0, len(raw), chunk * 2)]
        proc = None
    else:
        proc = subprocess.Popen(record_cmd(rate), stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        stream = None
    levels, peak, t0 = [], 0, time.monotonic()
    try:
        while time.monotonic() - t0 < seconds:
            buf = stream.pop(0) if stream else (proc.stdout.read(chunk * 2) if proc and proc.stdout else b"")
            if not buf:
                break
            a = array.array("h")
            a.frombytes(buf[: len(buf) // 2 * 2])
            if not a:
                continue
            rms = math.sqrt(sum(s * s for s in a) / len(a))
            peak = max(peak, max(abs(s) for s in a))
            levels.append(round(min(1.0, math.log10(1 + rms / 30) / 3), 3))
    finally:
        if proc:
            proc.terminate()
    top = max(levels) if levels else 0.0
    verdict = "no signal" if top < 0.08 else "too quiet" if top < 0.35 else "too loud (clipping)" if peak >= 32000 else "good"
    return {"ok": bool(levels), "levels": levels, "peak": peak, "max_level": top, "verdict": verdict,
            "mic": get("mic") or "default", "source": "file" if source_wav else "microphone"}


def play_cue(kind: str) -> None:
    """Optional start/stop sound ("sound_feedback")."""
    if not get("sound_feedback") or not shutil.which("pw-play"):
        return
    snd = {"start": "/usr/share/sounds/freedesktop/stereo/message.oga",
           "stop": "/usr/share/sounds/freedesktop/stereo/complete.oga"}.get(kind)
    if snd and os.path.exists(snd):
        subprocess.Popen(["pw-play", snd], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
