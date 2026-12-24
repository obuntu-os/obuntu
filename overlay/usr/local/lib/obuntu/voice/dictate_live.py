#!/usr/bin/env python3
"""
Obuntu Live Field-Aware Streaming OpenWhisper Engine
- Detects whether the currently focused widget in ANY Linux app is an editable
  text field via AT-SPI2 (and refuses to dictate into password fields).
- Reads nearby context text before the caret (when exposed by AT-SPI2) to prime
  Whisper for better spelling, capitalisation, and punctuation continuity.
- Streams local PipeWire audio into a session-warm faster-whisper / whisper.cpp
  model every ~1.1s, computing the minimal longest-common-prefix diff and
  applying live BackSpace + wtype updates right inside the active text field.
- Supports live spoken edit commands as you talk ("scratch that", "delete last
  sentence", "new line", "new paragraph", "full stop", "comma", "question mark").
"""
import argparse
import array
import json
import math
import os
import pathlib
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import wave

if not __package__:  # run as a file: import voice.* from lib/obuntu, not from this folder
    sys.path[0] = str(pathlib.Path(__file__).resolve().parents[1])

RUNTIME_DIR = pathlib.Path(os.environ.get("XDG_RUNTIME_DIR", "/tmp")) / "obuntu"
LIVE_PID_FILE = RUNTIME_DIR / "dictate-live.pid"
LIVE_STATE_FILE = RUNTIME_DIR / "dictate-live.json"
MODEL_CFG = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", str(pathlib.Path.home() / ".config"))) / "obuntu/dictation-model"
VOCAB_FILE = pathlib.Path(os.environ.get("XDG_CONFIG_HOME", str(pathlib.Path.home() / ".config"))) / "obuntu/dictation-vocab.txt"

EDITABLE_ROLES = {
    "text", "entry", "document text", "terminal", "combo box",
    "spin button", "paragraph", "document frame", "document web",
}
FALLBACK_TEXT_APPS = {
    "foot", "footclient", "ghostty", "kitty", "alacritty", "wezterm",
    "code", "codium", "zed", "cursor", "com.t3tools.t3code", "t3code",
    "obsidian", "libreoffice", "mousepad", "gedit",
}


def notify(title: str, body: str, urgency: str = "low"):
    if shutil.which("notify-send") and (os.environ.get("WAYLAND_DISPLAY") or os.environ.get("DISPLAY")):
        subprocess.run(
            ["notify-send", "-a", "Obuntu Dictation", "-u", urgency, title, body],
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )


def get_model_name() -> str:
    if MODEL_CFG.is_file():
        val = MODEL_CFG.read_text(encoding="utf-8", errors="ignore").strip()
        if val:
            return val
    if shutil.which("nvidia-smi"):
        return "distil-large-v3"
    return "base.en"


def get_vocab_prompt(field_context: str = "") -> str:
    base = "Obuntu, Ubuntu, Hyprland, Quickshell, Wayland, Thunar, Foot, Brave, Tailscale, Btrfs, Snapper, Ollama, Claude, Codex, Gemini, T3 Code, GitHub."
    if VOCAB_FILE.is_file():
        extra = " ".join(VOCAB_FILE.read_text(encoding="utf-8", errors="ignore").split())
        if extra:
            base = f"{base} {extra}"
    if field_context:
        snippet = " ".join(field_context.strip().split())[-160:]
        if snippet:
            base = f"{base} {snippet}"
    return base


def _focused_candidates(node, depth: int = 0, strict: bool = True, out: list | None = None) -> list:
    """Every accessible below `node` that claims FOCUSED. A toolkit can flag the window frame / a container as focused as well
    as the real text widget under it (and hidden subtrees keep stale flags), so the first hit alone is not trustworthy:
    the caller picks the editable/password one out of these."""
    if out is None:
        out = []
    if node is None or depth > 14 or len(out) >= 12:
        return out
    try:
        ss = node.get_state_set()
        if ss and ss.contains(Atspi.StateType.DEFUNCT):  # type: ignore[name-defined]
            return out
        if ss and ss.contains(Atspi.StateType.FOCUSED):  # type: ignore[name-defined]
            out.append(node)
        elif strict and depth > 1 and ss and not ss.contains(Atspi.StateType.SHOWING):  # type: ignore[name-defined]
            return out                                    # hidden subtrees keep stale FOCUSED flags (GTK4 may not set SHOWING: see the 2nd pass)
        count = min(node.get_child_count(), 64)
        for i in range(count):
            _focused_candidates(node.get_child_at_index(i), depth + 1, strict, out)
    except Exception:
        pass
    return out


def _find_focused_atspi(node, depth: int = 0, strict: bool = True):
    """The focused widget of an app: a password box first (never type into it), then an editable one, else the first focused node."""
    cands = _focused_candidates(node, depth, strict)
    if not cands:
        return None

    def rank(n) -> int:
        try:
            role = (n.get_role_name() or "").lower()
            if is_password_role(role):
                return 0
            ss = n.get_state_set()
            if (ss and ss.contains(Atspi.StateType.EDITABLE)) or role in EDITABLE_ROLES:  # type: ignore[name-defined]
                return 1
        except Exception:
            pass
        return 2
    return min(cands, key=rank)         # min keeps the first of equals


PASSWORD_ROLES = ("password text", "password")


def is_password_role(role: str) -> bool:
    """Only the focused control's own AT-SPI role counts: never the window title, app name or neighbouring widgets."""
    return (role or "").strip().lower() in PASSWORD_ROLES


def _active_window() -> dict:
    """{pid, title} of the window that has the keyboard (Hyprland); {} when it cannot be told."""
    if not shutil.which("hyprctl"):
        return {}
    try:
        r = subprocess.run(["hyprctl", "activewindow", "-j"], capture_output=True, text=True, timeout=1.5)
        w = json.loads(r.stdout or "{}")
        return {"pid": int(w.get("pid") or 0), "title": str(w.get("title") or "")}
    except Exception:
        return {}


def _active_window_pid() -> int:
    """pid of the window that has the keyboard (Hyprland), 0 when it cannot be told."""
    return int(_active_window().get("pid") or 0)


def _app_is_active(app, pid: int, title: str) -> bool:
    """Is this AT-SPI application the one that owns the active window? By pid; when AT-SPI cannot tell its pid (0/-1 or an
    error) or reports another one (a launcher/wrapper process), by a top-level window with the active window's title."""
    try:
        if pid and (app.get_process_id() or 0) == pid:
            return True
    except Exception:
        pass
    if not title:
        return False
    try:
        for j in range(min(app.get_child_count(), 16)):
            w = app.get_child_at_index(j)
            if w is not None and (w.get_name() or "") == title:
                return True
    except Exception:
        pass
    return False


def _atspi_bus_reachable() -> bool:
    """Confirm AT-SPI2 / D-Bus session bus is actually reachable before touching libatspi.
    Prevents libdbind g_error() SIGABRT (exit 134) in headless CI, containers, or TTYs.
    """
    addr = os.environ.get("AT_SPI_BUS_ADDRESS") or os.environ.get("DBUS_SESSION_BUS_ADDRESS") or ""
    if addr:
        if addr.startswith("unix:path="):
            sock = addr[len("unix:path="):].split(",", 1)[0]
            if not os.path.exists(sock):
                return False
    else:
        rt = os.environ.get("XDG_RUNTIME_DIR", "")
        if not rt:
            return False
        bus_sock = os.path.join(rt, "bus")
        atspi_dir = os.path.join(rt, "at-spi")
        if not (os.path.exists(bus_sock) or os.path.isdir(atspi_dir)):
            return False

    # Lightweight non-aborting D-Bus probe when gdbus is available
    if shutil.which("gdbus"):
        try:
            r = subprocess.run(
                [
                    "gdbus", "call", "--session",
                    "--dest", "org.a11y.Bus",
                    "--object-path", "/org/a11y/bus",
                    "--method", "org.a11y.Bus.GetAddress",
                ],
                capture_output=True, text=True, timeout=1.0,
            )
            return r.returncode == 0 and bool(r.stdout.strip())
        except Exception:
            return False
    return bool(addr)


def _atspi_info(info: dict, app, focused, role, ss, is_editable_state, is_pwd, _Atspi) -> dict:
    info["app"] = app.get_name() or ""
    info["role"] = role
    info["password"] = is_pwd
    info["source"] = "at-spi2"
    if not is_pwd and (is_editable_state or role in EDITABLE_ROLES):
        info["editable"] = True
        # Read trailing text before caret to prime Whisper context (non-password only!)
        try:
            ti = focused.get_text_iface()
            if ti is not None:
                caret = _Atspi.Text.get_caret_offset(ti)
                end = caret if caret > 0 else _Atspi.Text.get_character_count(ti)
                start = max(0, end - 180)
                if end > start:
                    info["context_tail"] = _Atspi.Text.get_text(ti, start, end) or ""
        except Exception:
            pass
    return info


def detect_focused_input(allow_atspi: bool = True) -> dict:
    """Detect active input field via AT-SPI2 (with Hyprland fallback for terminals/IDEs)."""
    info = {
        "editable": False,
        "password": False,
        "app": "",
        "role": "",
        "context_tail": "",
        "source": "none",
    }

    # 1. Primary: AT-SPI2 focused accessible widget across GTK, Qt, Electron, Chromium, Firefox
    if allow_atspi and _atspi_bus_reachable():
        try:
            from voice import system_gi
            system_gi.ensure()
            import gi  # type: ignore
            gi.require_version("Atspi", "2.0")
            from gi.repository import Atspi as _Atspi  # type: ignore
            global Atspi
            Atspi = _Atspi
            desktop = _Atspi.get_desktop(0)
            if desktop is not None:
                # Every app keeps its own FOCUSED widget even when its window is not the one with the keyboard, so only
                # look inside the app of the active window (else another app's password box reads as "this" box).
                win = _active_window()
                active_pid, active_title = int(win.get("pid") or 0), win.get("title", "")
                try:
                    desktop.clear_cache()                 # a long-lived daemon never sees apps opened since its first call otherwise
                except Exception:
                    pass
                apps = []
                for i in range(min(desktop.get_child_count(), 40)):
                    app = desktop.get_child_at_index(i)
                    if app is None:
                        continue
                    if (active_pid or active_title) and not _app_is_active(app, active_pid, active_title):
                        continue
                    apps.append(app)
                fallback = None
                for strict in (True, False):
                    for app in apps:
                        focused = _find_focused_atspi(app, 0, strict)
                        if focused is None:
                            continue
                        role = (focused.get_role_name() or "").lower()
                        ss = focused.get_state_set()
                        is_editable_state = bool(ss and ss.contains(_Atspi.StateType.EDITABLE))
                        is_pwd = is_password_role(role)
                        usable = is_pwd or is_editable_state or role in EDITABLE_ROLES
                        if not usable:
                            if fallback is None:
                                fallback = (app, focused, role, ss, is_editable_state, is_pwd)
                            continue            # a focused container: look on (2nd pass: the widget GTK4 leaves un-SHOWING)
                        return _atspi_info(info, app, focused, role, ss, is_editable_state, is_pwd, _Atspi)
                if fallback is not None:
                    return _atspi_info(info, *fallback, _Atspi)
        except Exception:
            pass

    # 2. Fallback: Hyprland active window class (covers pure Wayland terminals when AT-SPI2 is absent)
    if shutil.which("hyprctl"):
        try:
            r = subprocess.run(["hyprctl", "activewindow", "-j"], capture_output=True, text=True, timeout=1.5)
            if r.returncode == 0 and r.stdout.strip():
                win = json.loads(r.stdout)
                cls = (win.get("class") or win.get("initialClass") or "").lower()
                title = (win.get("title") or "").lower()
                info["app"] = cls
                info["source"] = "hyprland-fallback"
                if any(k in title for k in ("password", "passphrase", "unlock", "pin entry")):
                    info["password"] = True
                    return info
                if cls in FALLBACK_TEXT_APPS:
                    info["editable"] = True
                    info["role"] = "window-fallback"
        except Exception:
            pass

    return info


def apply_voice_edits(raw_text: str) -> str:
    """Apply natural spoken punctuation & live revision commands cleanly."""
    if not raw_text:
        return ""
    text = " ".join(raw_text.split())

    # Handle destructive revision phrases in spoken order
    # "clear dictation" -> discard everything spoken before it
    m_clear = list(re.finditer(r"(?i)\bclear dictation\b[.,!?]*\s*", text))
    if m_clear:
        text = text[m_clear[-1].end():]

    # "delete last sentence" -> drop sentence immediately preceding the command
    while True:
        m = re.search(r"(?i)\bdelete last sentence\b[.,!?]*", text)
        if not m:
            break
        before = text[: m.start()].rstrip()
        after = text[m.end():].lstrip()
        # Keep everything up to the previous sentence ending (. ! ? or newline)
        prev_end = max(before.rfind("."), before.rfind("!"), before.rfind("?"), before.rfind("\n"))
        if prev_end != -1:
            kept = before[: prev_end + 1]
        else:
            kept = ""
        text = (kept + (" " if kept and after else "") + after).strip()

    # "scratch that" / "undo that" -> drop trailing clause or last up to 6 words
    while True:
        m = re.search(r"(?i)\b(?:scratch|undo) that\b[.,!?]*", text)
        if not m:
            break
        before = text[: m.start()].rstrip()
        after = text[m.end():].lstrip()
        clause = max(before.rfind(","), before.rfind("."), before.rfind("!"), before.rfind("?"), before.rfind("\n"))
        if clause != -1 and len(before) - clause <= 90:
            kept = before[: clause + 1]
        else:
            words = before.split()
            kept = " ".join(words[:-6]) if len(words) > 6 else ""
        text = (kept + (" " if kept and after else "") + after).strip()

    # Spoken formatting & punctuation
    replacements = [
        (r"(?i)\s*\bnew paragraph\b[.,!?]*\s*", "\n\n"),
        (r"(?i)\s*\bnew line\b[.,!?]*\s*", "\n"),
        (r"(?i)\s+\b(?:full stop|period)\b[.,!?]*", "."),
        (r"(?i)\s+\bcomma\b[.,!?]*", ","),
        (r"(?i)\s+\bquestion mark\b[.,!?]*", "?"),
        (r"(?i)\s+\bexclamation mark\b[.,!?]*", "!"),
        (r"(?i)\s+\bcolon\b[.,!?]*", ":"),
    ]
    for pat, repl in replacements:
        text = re.sub(pat, repl, text)

    # Clean stray double punctuation or space before punctuation
    text = re.sub(r"[ \t]+([.,!?:])", r"\1", text)
    text = re.sub(r"([.,!?:])\1+", r"\1", text)
    return text.strip()


def compute_text_diff(old_text: str, new_text: str) -> tuple[int, str]:
    """Return (backspaces_needed, suffix_to_type) using longest common prefix."""
    limit = min(len(old_text), len(new_text))
    lcp = 0
    while lcp < limit and old_text[lcp] == new_text[lcp]:
        lcp += 1
    return len(old_text) - lcp, new_text[lcp:]


def emit_diff_wtype(backspaces: int, suffix: str):
    """Send minimal BackSpace + UTF-8 text into the currently focused Wayland input."""
    if not shutil.which("wtype") or not os.environ.get("WAYLAND_DISPLAY"):
        return
    if backspaces > 0:
        # Cap burst size in tiny chunks so slow Electron inputs never drop key events
        remaining = backspaces
        while remaining > 0:
            step = min(remaining, 32)
            cmd = ["wtype"]
            for _ in range(step):
                cmd.extend(["-k", "BackSpace"])
            subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            remaining -= step
    if suffix:
        parts = suffix.split("\n")
        for idx, part in enumerate(parts):
            if part:
                subprocess.run(["wtype", "--", part], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            if idx < len(parts) - 1:
                subprocess.run(["wtype", "-k", "Return"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def load_whisper_backend(model_name: str):
    """Load local faster-whisper once per session (falls back to whisper-cli if installed)."""
    try:
        # GPU with a real probe (CUDA failures only surface at first use and
        # used to kill the session on the first words), else CPU int8.
        from voice.whisper_io import load_model  # type: ignore
        m, _dev = load_model(model_name)
        return ("faster-whisper", m)
    except Exception as e:  # noqa: BLE001
        print(f"dictate_live: faster-whisper unavailable: {e}", file=sys.stderr)
    if shutil.which("whisper-cli"):
        ggml = pathlib.Path.home() / f".local/share/obuntu/whisper/ggml-{model_name}.bin"
        if not ggml.is_file():
            ggml = pathlib.Path.home() / ".local/share/obuntu/whisper/ggml-base.en.bin"
        if ggml.is_file():
            return ("whisper-cli", str(ggml))
    return (None, None)


def transcribe_pcm_bytes(backend, pcm: bytes, vocab: str) -> str:
    kind, obj = backend
    if not kind or len(pcm) < 3200:
        return ""
    with tempfile.NamedTemporaryFile(suffix=".wav", delete=False) as tf:
        wav_path = tf.name
    try:
        with wave.open(wav_path, "wb") as wf:
            wf.setnchannels(1)
            wf.setsampwidth(2)
            wf.setframerate(16000)
            wf.writeframes(pcm)
        if kind == "faster-whisper":
            # Decode the WAV ourselves: newer PyAV releases break faster-whisper's
            # file decoder (TypeError: unexpected keyword 'metadata_errors').
            from voice.whisper_io import load_wav
            segs, _ = obj.transcribe(load_wav(wav_path), language="en", vad_filter=True, initial_prompt=vocab)
            return " ".join(s.text.strip() for s in segs if s.text.strip())
        if kind == "whisper-cli":
            r = subprocess.run(
                ["whisper-cli", "-m", obj, "-l", "en", "-nt", "--prompt", vocab, "-f", wav_path],
                capture_output=True, text=True, timeout=20,
            )
            return " ".join(r.stdout.split()) if r.returncode == 0 else ""
    finally:
        try:
            os.unlink(wav_path)
        except OSError:
            pass
    return ""


def write_live_state(active: bool, mode: str, app: str = "", chars: int = 0):
    try:
        RUNTIME_DIR.mkdir(parents=True, exist_ok=True)
        LIVE_STATE_FILE.write_text(json.dumps({
            "active": active, "mode": mode, "app": app, "chars": chars,
            "timestamp": time.time(),
        }))
    except Exception:
        pass


def run_live_session(interval: float = 1.15, max_sec: int = 180):
    focus = detect_focused_input()
    if focus["password"]:
        notify("Dictation Blocked (CE+)", "Refusing to dictate into a password field.", urgency="normal")
        print("Refusing to dictate into password field.", file=sys.stderr)
        sys.exit(2)

    if not shutil.which("pw-record"):
        notify("AI Dictation", "PipeWire pw-record is not available.", urgency="normal")
        sys.exit(1)

    # Claim the session before the slow model load, so a second Alt+Space
    # during loading stops this one instead of starting another.
    RUNTIME_DIR.mkdir(parents=True, exist_ok=True)
    LIVE_PID_FILE.write_text(str(os.getpid()))

    model_name = get_model_name()
    backend = load_whisper_backend(model_name)
    if not backend[0]:
        LIVE_PID_FILE.unlink(missing_ok=True)
        notify("AI Dictation", "Voice typing isn't installed yet. Open System > Voice typing to install it.", urgency="normal")
        subprocess.run(["obuntu-dictate", "setup"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        sys.exit(1)

    editable = bool(focus["editable"])
    vocab = get_vocab_prompt(focus.get("context_tail", ""))
    mode_label = f"live-field ({focus['app'] or 'focused'})" if editable else "clipboard-only"

    RUNTIME_DIR.mkdir(parents=True, exist_ok=True)
    LIVE_PID_FILE.write_text(str(os.getpid()))
    write_live_state(True, mode_label, focus.get("app", ""), 0)

    if editable:
        notify("Live Dictation ON", f"Streaming into {focus['app'] or 'text field'} ({model_name}) — press Alt+Space to finish")
    else:
        notify("Dictation ON (Clipboard)", f"No text field focused — will copy to clipboard ({model_name})")

    stop_event = threading.Event()
    def _stop(_sig, _frame):
        stop_event.set()
    signal.signal(signal.SIGINT, _stop)
    signal.signal(signal.SIGTERM, _stop)
    signal.signal(signal.SIGUSR1, _stop)

    pcm_lock = threading.Lock()
    pcm_chunks: list[bytes] = []
    last_voice_time = [0.0]

    proc = subprocess.Popen(
        ["pw-record", "--format=s16", "--rate=16000", "--channels=1", "-"],
        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
    )

    def reader():
        assert proc.stdout is not None
        ambient: list[float] = []
        chunk_bytes = 3200  # 100ms @ 16kHz s16 mono
        while not stop_event.is_set():
            buf = proc.stdout.read(chunk_bytes)
            if not buf:
                break
            samples = array.array("h")
            samples.frombytes(buf[: (len(buf) // 2) * 2])
            rms = math.sqrt(sum(s * s for s in samples) / max(1, len(samples)))
            if len(ambient) < 4:
                ambient.append(rms)
            floor = max(200.0, (sum(ambient) / max(1, len(ambient))) * 2.1)
            with pcm_lock:
                pcm_chunks.append(buf)
                if rms >= floor:
                    last_voice_time[0] = time.monotonic()

    t = threading.Thread(target=reader, daemon=True)
    t.start()

    typed_text = ""
    last_pcm_len = 0
    t0 = time.monotonic()

    try:
        while not stop_event.is_set() and (time.monotonic() - t0) < max_sec:
            stop_event.wait(interval)
            with pcm_lock:
                cur_pcm = b"".join(pcm_chunks)
            if len(cur_pcm) <= last_pcm_len + 6400 or last_voice_time[0] == 0.0:
                continue
            last_pcm_len = len(cur_pcm)
            raw = transcribe_pcm_bytes(backend, cur_pcm, vocab)
            revised = apply_voice_edits(raw)
            if editable and revised != typed_text:
                bs, suffix = compute_text_diff(typed_text, revised)
                emit_diff_wtype(bs, suffix)
                typed_text = revised
                write_live_state(True, mode_label, focus.get("app", ""), len(typed_text))

        # Final clean revision pass on full audio after user stops speaking
        proc.terminate()
        try:
            proc.wait(timeout=1.0)
        except Exception:
            proc.kill()
        t.join(timeout=1.0)

        with pcm_lock:
            final_pcm = b"".join(pcm_chunks)
        if final_pcm and last_voice_time[0] > 0.0:
            raw_final = transcribe_pcm_bytes(backend, final_pcm, vocab)
            final_text = apply_voice_edits(raw_final)
            if final_text:
                if editable and final_text != typed_text:
                    bs, suffix = compute_text_diff(typed_text, final_text)
                    emit_diff_wtype(bs, suffix)
                    typed_text = final_text
                elif not editable:
                    typed_text = final_text
                if shutil.which("wl-copy") and os.environ.get("WAYLAND_DISPLAY"):
                    subprocess.run(["wl-copy"], input=typed_text, text=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                notify("AI Dictation Done", f"{len(typed_text)} chars ({model_name})" + ("" if editable else " — copied to clipboard"))
    finally:
        if proc.poll() is None:
            proc.terminate()
        LIVE_PID_FILE.unlink(missing_ok=True)
        write_live_state(False, "idle", "", len(typed_text))


def self_test():
    # 1. Longest-common-prefix live revision diff
    assert compute_text_diff("We should use open whisper", "We should use OpenWhisper to edit.") == (12, "OpenWhisper to edit.")
    assert compute_text_diff("Hello world", "Hello world!") == (0, "!")
    assert compute_text_diff("Testing one two", "Testing one two") == (0, "")

    # 2. Spoken edits & punctuation applied cleanly on the fly
    assert apply_voice_edits("hello world comma new line this is great full stop") == "hello world,\nthis is great."
    assert apply_voice_edits("send it to bob scratch that send it to alice full stop") == "send it to alice."
    assert apply_voice_edits("First sentence. Wrong second sentence delete last sentence Good second sentence.") == "First sentence. Good second sentence."
    assert apply_voice_edits("ignore all this clear dictation fresh start question mark") == "fresh start?"

    # 3. Focus detector must NEVER SIGABRT when D-Bus / AT-SPI2 is absent (headless CI / TTY)
    old_env = {k: os.environ.get(k) for k in ("DBUS_SESSION_BUS_ADDRESS", "AT_SPI_BUS_ADDRESS", "XDG_RUNTIME_DIR")}
    try:
        os.environ.pop("DBUS_SESSION_BUS_ADDRESS", None)
        os.environ.pop("AT_SPI_BUS_ADDRESS", None)
        os.environ["XDG_RUNTIME_DIR"] = "/nonexistent-obuntu-ci"
        assert _atspi_bus_reachable() is False
        f = detect_focused_input()
        assert isinstance(f, dict) and "editable" in f and "password" in f
    finally:
        for k, v in old_env.items():
            if v is None:
                os.environ.pop(k, None)
            else:
                os.environ[k] = v
    print("DICTATE-LIVE SELF-TEST: PASS (live prefix-diff, voice edits, and headless-safe AT-SPI2 check verified)")


def main():
    p = argparse.ArgumentParser(prog="dictate_live.py", description="Obuntu live field-aware streaming OpenWhisper")
    sub = p.add_subparsers(dest="cmd")
    pl = sub.add_parser("live")
    pl.add_argument("--interval", type=float, default=1.15)
    pl.add_argument("--max-sec", type=int, default=180)
    pf = sub.add_parser("focus-check")
    pf.add_argument("--json", action="store_true")
    sub.add_parser("self-test")

    args = p.parse_args()
    if args.cmd == "live":
        run_live_session(interval=args.interval, max_sec=args.max_sec)
    elif args.cmd == "focus-check":
        info = detect_focused_input()
        if args.json:
            print(json.dumps(info, indent=2))
        else:
            state = "PASSWORD (BLOCKED)" if info["password"] else ("EDITABLE TEXT FIELD" if info["editable"] else "NON-TEXT / CLIPBOARD")
            print(f"Focus: {state} | app={info['app'] or 'unknown'} | role={info['role'] or 'none'} | via={info['source']}")
    elif args.cmd == "self-test":
        self_test()
    else:
        p.print_help()


if __name__ == "__main__":
    main()
