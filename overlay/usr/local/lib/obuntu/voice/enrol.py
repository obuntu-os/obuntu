"""Obuntu Voice enrolment: read ~30 short prompts aloud so Obuntu learns a voice.

Runtime copy of the design in tools/datasets/voice_adapt.py (prompt list "obuntu-voice-prompts/1",
check_wav quality checks, takes.jsonl resume log), stored per profile:
  ~/.local/share/obuntu/voice-profiles/<id>/enrol/
     prompts.jsonl        header + {"id","text","category","split","est_seconds"}
     takes.jsonl          {"id","wav","sha256","seconds","quality","status": ok|rerecord|skipped,"ts"}
     recordings/<id>.wav  16 kHz mono 16-bit PCM (0600)
Every 8th prompt is held out (never trained on) to measure speech-recognition tuning.

record_prompt() records ONE prompt with the chosen microphone (store.record_cmd) and stops by
itself shortly after you finish speaking; it writes a live level to
$XDG_RUNTIME_DIR/obuntu/voice-enrol.json for the panel's meter. `source_wav` replaces the
microphone (tests). finish() turns the good takes into speaker embeddings.
"""
from __future__ import annotations

import array
import hashlib
import json
import math
import os
import pathlib
import random
import re
import shutil
import subprocess
import sys
import time
import wave

from voice import profiles as vp

FORMAT = "obuntu-voice-prompts/1"
RATE = 16000
SECONDS_PER_WORD = 0.45
OVERHEAD_S = 2.5
LEVEL_FILE = vp.RUNTIME / "voice-enrol.json"
STOP_FILE = vp.RUNTIME / "voice-enrol.stop"

# Self-written, phonetically varied sentences (no third-party prompt corpus).
PHONETIC = (
    "the quick brown fox jumps over the lazy dog", "she sells sea shells by the sea shore",
    "a large fawn jumped quickly over white zinc boxes", "please check the third thick thread",
    "my zoom call starts at quarter past nine", "few yellow ukuleles were heard in june",
    "the weather this thursday will be wet and windy", "bring the orange juice and the cheese sandwich",
    "she should push the button to shut the shed", "light the ninth candle at noon",
    "the vet felt the vivid velvet vest", "how now brown cow said the playful owl",
    "measure the azure vision on the beige garage wall", "jack quietly moved up front and seized the big ball of wax",
)
COMMANDS = (
    "hey obuntu open the files app", "turn on dark mode", "what's using my cpu", "take a screenshot",
    "mute the microphone", "turn the volume down", "switch to light mode", "lock the screen",
    "open the network panel", "turn bluetooth off", "show me my calendar", "close this window",
    "hey obuntu what time is it", "make the screen brighter", "pause the music", "next track please",
    "search the web for train times", "start a new note", "turn on do not disturb", "open the settings",
)
APPS = ("firefox", "files", "terminal", "settings", "calculator", "text editor", "thunderbird", "libreoffice writer",
        "visual studio code", "spotify", "obsidian", "the camera", "brave", "the calendar")
APP_FRAMES = ("open {app}", "close {app}", "switch to {app}", "launch {app} please")
NUMBERS = ("switch to workspace {n}", "set the volume to {p} percent", "move this window to workspace {n}",
           "brightness to {p} percent", "remind me in {n} minutes")


def est_seconds(text: str) -> float:
    return round(OVERHEAD_S + SECONDS_PER_WORD * len(text.split()), 1)


def build_prompts(vocab=(), count: int = 30, seed: int = 7, start: int = 1, avoid=()) -> list[dict]:
    """`count` short prompts: Obuntu commands, app names, numbers, phonetic cover and the
    person's own words, interleaved so stopping early still covers everything."""
    rng = random.Random(seed)
    pool: dict[str, list[dict]] = {
        "command": [{"text": t, "category": "command"} for t in COMMANDS],
        "app": [{"text": rng.choice(APP_FRAMES).format(app=a), "category": "app"} for a in APPS],
        "phonetic": [{"text": t, "category": "phonetic"} for t in PHONETIC],
        "number": [{"text": f.format(n=rng.randint(2, 9), p=rng.choice((20, 35, 50, 75))), "category": "number"}
                   for f in NUMBERS for _ in range(2)],
        "vocab": [],
    }
    for w in vocab:
        w = re.sub(r"\s+", " ", str(w)).strip()
        if w:
            pool["vocab"] += [{"text": f"please type {w}", "category": "vocab"},
                              {"text": f"{w} is on my list today", "category": "vocab"}]
    for v in pool.values():
        rng.shuffle(v)
    order = ["command", "phonetic", "app", "vocab", "command", "number", "phonetic"]
    out: list[dict] = []
    seen = {str(a).lower() for a in avoid}
    while len(out) < count and any(pool.values()):
        for c in order:
            if len(out) >= count:
                break
            while pool[c]:
                p = pool[c].pop()
                if p["text"].lower() not in seen:
                    seen.add(p["text"].lower())
                    out.append(p)
                    break
    for i, p in enumerate(out, start=start):
        p.update(id=f"p{i:04d}", split="heldout" if i % 8 == 0 else "train", est_seconds=est_seconds(p["text"]))
    return out


# ---------------------------------------------------------------- storage
def enrol_dir(pid: str) -> pathlib.Path:
    d = vp.profile_dir(pid)
    if not (d / "profile.json").exists():
        raise KeyError(f"no voice profile {pid!r}")
    root = vp._private_dir(d / "enrol")
    vp._private_dir(root / "recordings")
    return root


def write_prompts(root: pathlib.Path, prompts: list[dict]) -> None:
    lines = [json.dumps({"format": FORMAT, "count": len(prompts),
                         "est_minutes": round(sum(p["est_seconds"] for p in prompts) / 60, 1),
                         "split_rule": "every 8th prompt is held out"})]
    lines += [json.dumps(p, ensure_ascii=False) for p in prompts]
    path = root / "prompts.jsonl"
    tmp = path.with_suffix(".tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        f.write("\n".join(lines) + "\n")
    os.replace(tmp, path)


def read_prompts(root: pathlib.Path) -> list[dict]:
    try:
        lines = [json.loads(ln) for ln in (root / "prompts.jsonl").read_text(encoding="utf-8").splitlines() if ln.strip()]
    except (OSError, ValueError):
        return []
    if not lines or lines[0].get("format") != FORMAT:
        return []
    return lines[1:]


def start(pid: str, count: int = 30) -> dict:
    """Make the prompt list (kept when it already exists: enrolment is resumable)."""
    root = enrol_dir(pid)
    if not read_prompts(root):
        from voice import store as vs
        p = vp.get(pid)
        vocab = list(p["asr"]["vocab"])[:6] + [w for w in vs.dictionary()[:4] if w not in p["asr"]["vocab"]]
        write_prompts(root, build_prompts(vocab, count=count, seed=int.from_bytes(os.urandom(2), "big")))
    return progress(pid)


def more(pid: str, count: int = 40) -> dict:
    """Add more prompts (speech-recognition tuning wants a few minutes of speech)."""
    root = enrol_dir(pid)
    cur = read_prompts(root)
    extra = build_prompts(vp.vocab_for({"vocab": vp.get(pid)["asr"]["vocab"]}), count=count,
                          seed=len(cur) + 99, start=len(cur) + 1, avoid=[p["text"] for p in cur])
    # the pools are small: let phrases repeat with a different number/app frame rather than run dry
    if len(extra) < count:
        extra += build_prompts((), count=count - len(extra), seed=len(cur) + 7, start=len(cur) + len(extra) + 1,
                               avoid=[p["text"] for p in cur + extra])
    write_prompts(root, cur + extra)
    return progress(pid)


def _latest(root: pathlib.Path) -> dict[str, dict]:
    latest: dict[str, dict] = {}
    try:
        for ln in (root / "takes.jsonl").read_text().splitlines():
            if ln.strip():
                try:
                    t = json.loads(ln)
                    latest[t["id"]] = t
                except (ValueError, KeyError):
                    pass
    except OSError:
        pass
    return latest


def progress(pid: str) -> dict:
    root = vp.profile_dir(pid) / "enrol"
    prompts = read_prompts(root) if root.is_dir() else []
    latest = _latest(root) if root.is_dir() else {}
    done = [p["id"] for p in prompts if latest.get(p["id"], {}).get("status") in ("ok", "skipped")]
    good = [p for p in prompts if latest.get(p["id"], {}).get("status") == "ok"]
    nxt = next((p for p in prompts if p["id"] not in done), None)
    last = latest.get(nxt["id"]) if nxt else None
    return {"total": len(prompts), "done": len(done), "good": len(good), "next": nxt,
            "next_index": (prompts.index(nxt) + 1) if nxt else len(prompts),
            "last_problem": (last or {}).get("quality", {}).get("problems", []) if last and last.get("status") == "rerecord" else [],
            "seconds_recorded": round(sum(latest[p["id"]].get("seconds", 0) for p in good), 1),
            "heldout_good": sum(1 for p in good if p.get("split") == "heldout")}


# ---------------------------------------------------------------- quality
def check_wav(path, *, min_s: float = 0.6, max_s: float = 20.0) -> dict:
    """Level, clipping and silence checks for one take (16-bit PCM WAV). Pure stdlib.
    Same rules as tools/datasets/voice_adapt.py; problems are plain-English re-record hints."""
    with wave.open(str(path), "rb") as w:
        rate, ch, width, n = w.getframerate(), w.getnchannels(), w.getsampwidth(), w.getnframes()
        raw = w.readframes(n)
    if width != 2:
        return {"ok": False, "problems": ["unsupported format: need 16-bit PCM"], "seconds": n / max(1, rate)}
    a = array.array("h")
    a.frombytes(raw)
    if sys.byteorder == "big":
        a.byteswap()
    if ch > 1:
        a = array.array("h", a[::ch])
    secs = len(a) / max(1, rate)
    if not a:
        return {"ok": False, "problems": ["nothing was recorded: check the microphone"], "seconds": 0.0}
    peak = max(abs(min(a)), abs(max(a)))
    rms = math.sqrt(sum(x * x for x in a) / len(a))
    clip = sum(1 for x in a if x >= 32700 or x <= -32700) / len(a)
    win = max(1, rate // 50)
    frames = [math.sqrt(sum(x * x for x in a[i:i + win]) / max(1, len(a[i:i + win]))) for i in range(0, len(a), win)]
    floor = sorted(frames)[max(0, len(frames) // 10)]
    gate = max(300.0, floor * 3.0)
    voiced = [f > gate for f in frames]
    speech_ratio = sum(voiced) / len(voiced)

    def db(v: float) -> float:
        return round(20 * math.log10(max(v, 1.0) / 32768.0), 1)

    q = {"seconds": round(secs, 2), "rate": rate, "peak_dbfs": db(peak), "rms_dbfs": db(rms),
         "clip_ratio": round(clip, 5), "speech_ratio": round(speech_ratio, 3)}
    problems = []
    if rate < 16000:
        problems.append("sample rate below 16 kHz")
    if secs < min_s:
        problems.append("too short: read the whole sentence")
    if secs > max_s:
        problems.append("too long: stop after the sentence")
    if peak < 1000 or q["rms_dbfs"] < -45:
        problems.append("too quiet: move closer to the microphone or raise its level")
    if clip > 0.001:
        problems.append("too loud: move back a little or lower the microphone level")
    if speech_ratio < 0.15 and not any(p.startswith("too quiet") for p in problems):
        problems.append("mostly silence: nothing was heard")
    q["problems"] = problems
    q["ok"] = not problems
    return q


# ---------------------------------------------------------------- recording
def _write_level(**kw) -> None:
    try:
        vp.RUNTIME.mkdir(parents=True, exist_ok=True)
        tmp = LEVEL_FILE.with_suffix(".tmp")
        tmp.write_text(json.dumps({**kw, "ts": time.time()}))
        os.replace(tmp, LEVEL_FILE)
    except OSError:
        pass


def recorder_cmd() -> list[str]:
    """Raw 16 kHz s16 mono to stdout, from the first recorder that is installed:
    pw-record (PipeWire), then arecord (ALSA), then ffmpeg. RuntimeError (plain words) if none."""
    if shutil.which("pw-record"):
        from voice import store as vs
        return vs.record_cmd(RATE)[:-1] + ["--media-name=Obuntu Voice (learning a voice)", "-"]
    if shutil.which("arecord"):
        return ["arecord", "-q", "-t", "raw", "-f", "S16_LE", "-r", str(RATE), "-c", "1"]
    if shutil.which("ffmpeg"):
        return ["ffmpeg", "-loglevel", "quiet", "-f", "pulse", "-i", "default", "-ac", "1", "-ar", str(RATE),
                "-f", "s16le", "-"]
    raise RuntimeError("no recording tool is installed: install pipewire (pw-record) or alsa-utils (arecord)")


def _pcm_stream(source_wav: str | None):
    """Yields 100 ms chunks of 16 kHz s16 mono: from the microphone, or a file (tests)."""
    chunk = RATE // 10 * 2
    if source_wav:
        with wave.open(source_wav, "rb") as w:
            if w.getframerate() != RATE or w.getnchannels() != 1 or w.getsampwidth() != 2:
                raise ValueError("test recordings must be 16 kHz mono 16-bit WAV")
            raw = w.readframes(w.getnframes())
        for i in range(0, len(raw), chunk):
            yield raw[i:i + chunk]
        return
    try:
        proc = subprocess.Popen(recorder_cmd(), stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    except OSError as e:
        raise RuntimeError("the microphone can't be used: " + str(e)) from e
    try:
        while True:
            buf = proc.stdout.read(chunk) if proc.stdout else b""
            if not buf:
                return
            yield buf
    finally:
        if proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=1)
            except subprocess.TimeoutExpired:
                proc.kill()


def _chain(first, rest):
    if first is not None:
        yield first
    yield from rest


def record_prompt(pid: str, prompt_id: str, max_seconds: float = 8.0, source_wav: str | None = None) -> dict:
    """Record one prompt; stops ~0.9 s after the speech ends (or at max_seconds / Stop button).
    Returns the take {"id", "status": ok|rerecord, "quality": {...}} plus progress."""
    root = enrol_dir(pid)
    prompt = next((p for p in read_prompts(root) if p["id"] == prompt_id), None)
    if prompt is None:
        raise KeyError(f"no prompt {prompt_id!r}")
    try:
        STOP_FILE.unlink()
    except OSError:
        pass
    out = bytearray()
    floor, heard, quiet, t0 = None, False, 0, time.monotonic()
    levels: list[float] = []
    _write_level(state="recording", profile=pid, prompt=prompt_id, level=0.0, levels=[])
    try:
        stream = _pcm_stream(source_wav)
        first = next(stream, None)
    except (RuntimeError, ValueError):
        _write_level(state="error", profile=pid, prompt=prompt_id, level=0.0, levels=[])
        raise
    for buf in _chain(first, stream):
        out += buf
        a = array.array("h")
        a.frombytes(buf[: len(buf) // 2 * 2])
        rms = math.sqrt(sum(s * s for s in a) / max(1, len(a)))
        floor = rms if floor is None else (min(floor, rms) if not heard else floor)
        lv = round(min(1.0, math.log10(1 + rms / 30) / 3), 3)
        levels = (levels + [lv])[-24:]
        _write_level(state="recording", profile=pid, prompt=prompt_id, level=lv, levels=levels,
                     seconds=round(len(out) / (RATE * 2), 1))
        loud = rms >= max(350.0, (floor or 0) * 3.0)
        if loud:
            heard, quiet = True, 0
        elif heard:
            quiet += 1
        secs = len(out) / (RATE * 2)
        if (heard and quiet >= 9) or secs >= max_seconds or STOP_FILE.exists():
            break
        if not heard and secs >= 5.0:
            break                                       # nothing said: report "mostly silence"
    if source_wav is None and time.monotonic() - t0 < 0.2:
        _write_level(state="error", profile=pid, prompt=prompt_id, level=0.0, levels=[])
        raise RuntimeError("the microphone isn't available")
    wav = root / "recordings" / f"{prompt_id}.wav"
    tmp = wav.with_suffix(".tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "wb") as f, wave.open(f, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes(bytes(out))
    os.replace(tmp, wav)
    os.chmod(wav, 0o600)
    take = record_take(root, prompt_id, wav)
    _write_level(state="checked", profile=pid, prompt=prompt_id, level=0.0, levels=levels, ok=take["status"] == "ok",
                 problems=take["quality"].get("problems", []))
    return {**take, "prompt": prompt, "progress": progress(pid)}


def record_take(root: pathlib.Path, prompt_id: str, wav: pathlib.Path, status: str | None = None) -> dict:
    q = check_wav(wav)
    row = {"id": prompt_id, "wav": str(wav.relative_to(root)), "sha256": hashlib.sha256(wav.read_bytes()).hexdigest(),
           "seconds": q["seconds"], "quality": q, "status": status or ("ok" if q["ok"] else "rerecord"), "ts": time.time()}
    fd = os.open(root / "takes.jsonl", os.O_WRONLY | os.O_CREAT | os.O_APPEND | getattr(os, "O_NOFOLLOW", 0), 0o600)
    with os.fdopen(fd, "a", encoding="utf-8") as f:
        f.write(json.dumps(row) + "\n")
    return row


def skip(pid: str, prompt_id: str) -> dict:
    root = enrol_dir(pid)
    row = {"id": prompt_id, "wav": "", "sha256": "", "seconds": 0, "quality": {}, "status": "skipped", "ts": time.time()}
    fd = os.open(root / "takes.jsonl", os.O_WRONLY | os.O_CREAT | os.O_APPEND, 0o600)
    with os.fdopen(fd, "a", encoding="utf-8") as f:
        f.write(json.dumps(row) + "\n")
    return progress(pid)


def stop_recording() -> None:
    """The panel's Stop button: the recorder ends the take at its next 100 ms chunk."""
    try:
        vp.RUNTIME.mkdir(parents=True, exist_ok=True)
        STOP_FILE.write_text("stop")
    except OSError:
        pass


def good_takes(pid: str) -> list[tuple[pathlib.Path, dict]]:
    root = vp.profile_dir(pid) / "enrol"
    prompts = {p["id"]: p for p in read_prompts(root)}
    return [(root / t["wav"], prompts[i]) for i, t in _latest(root).items()
            if t.get("status") == "ok" and i in prompts and (root / t["wav"]).is_file()]


def _wav_pcm(path: pathlib.Path) -> bytes:
    with wave.open(str(path), "rb") as w:
        return w.readframes(w.getnframes())


def finish(pid: str) -> dict:
    """Speaker embeddings from every good take; the profile is then recognised."""
    takes = good_takes(pid)
    if len(takes) < vp.MIN_EMBEDDINGS:
        return {"ok": False, "error": f"record at least {vp.MIN_EMBEDDINGS} prompts first ({len(takes)} so far)"}
    st = vp.backend_status()
    if not st["available"]:
        return {"ok": False, "error": "Speaker recognition isn't installed yet: " + (st.get("reason") or "model missing"),
                "need_model": True}
    vecs = []
    for wav, _p in takes:
        e = vp.embed_pcm(_wav_pcm(wav))
        if e:
            vecs.append(e)
    if len(vecs) < vp.MIN_EMBEDDINGS:
        return {"ok": False, "error": "the recordings were too short to learn this voice: record a few more"}
    res = vp.set_embeddings(pid, vecs, st.get("model", ""))
    vp.update(pid, enrolled=True)
    return {"ok": True, **res, "progress": progress(pid)}


def identify_file(path: str) -> dict:
    """Who is speaking in a WAV file (16 kHz mono 16-bit)."""
    vp.backend_status()                       # load the model first: time only the recognition
    pcm = _wav_pcm(pathlib.Path(path))
    t0 = time.perf_counter()
    emb = vp.embed_pcm(pcm)
    ms = round((time.perf_counter() - t0) * 1000, 1)
    if emb is None:
        st = vp.backend_status()
        return {**vp.unknown(reason="speaker recognition isn't available" if not st["available"] else "too short"),
                "ms": ms, "backend": st}
    return {**vp.identify(emb), "ms": ms}


def wipe_recordings(pid: str) -> None:
    root = vp.profile_dir(pid) / "enrol"
    if root.is_dir() and not root.is_symlink():
        shutil.rmtree(root)
