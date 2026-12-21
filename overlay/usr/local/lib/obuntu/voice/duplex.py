"""Talk over the assistant: PipeWire echo cancellation for Obuntu Voice (Experimental, off by default).

Without it the microphone also hears the assistant's own voice and the music, so the assistant has to stop
listening while it speaks. With it, PipeWire's WebRTC echo canceller (libpipewire-module-echo-cancel, monitor
mode: it uses what is really going out of the speakers as the reference, so music and every app are cancelled,
not only our own voice) makes one extra microphone, "Obuntu echo-free mic". Obuntu Voice records from that one
while talk-over is on, so you can interrupt the assistant mid-sentence.

What it never does: touch the hardware microphone gain (the WirePlumber soft-mixer drop-in and
obuntu-mic-level keep owning that; the canceller runs with its own gain control and noise suppression OFF),
replace your default microphone (the new one is only used by Obuntu Voice), or change your "Voice Mic" filter
chain: if that chain exists the canceller listens to IT, so its high-pass filter stays in front.

Two ways to turn it on (`obuntu-voice-duplex on`): now (loaded into the running PipeWire, gone at logout
unless --persistent) and persistent (a drop-in in ~/.config/pipewire/pipewire.conf.d, picked up at next login).
"""
from __future__ import annotations

import json
import os
import pathlib
import re
import shutil
import signal
import subprocess
import time
from typing import Any

NODE = "obuntu_echo_free_mic"
CAPTURE_NODE = "obuntu_aec_capture"
CONF_NAME = "70-obuntu-echo-cancel.conf"
VOICE_MIC = "voice_mic"                  # the filter-chain node of the "Voice Mic" drop-in, when someone has one


def user_conf_path() -> pathlib.Path:
    base = pathlib.Path(os.environ.get("XDG_CONFIG_HOME") or pathlib.Path.home() / ".config")
    return base / "pipewire/pipewire.conf.d" / CONF_NAME


def _q(v: str) -> str:
    return '"' + re.sub(r'[^A-Za-z0-9_.:@+-]', "", v) + '"'


def module_args(mic: str | None = None, sink: str | None = None) -> str:
    """The module arguments in PipeWire's relaxed-JSON. mic/sink = node names to pin (None = the defaults)."""
    cap = f'node.name = "{CAPTURE_NODE}" node.passive = true' + (f" target.object = {_q(mic)}" if mic else "")
    play = 'node.name = "obuntu_aec_reference" node.passive = true' + (f" target.object = {_q(sink)}" if sink else "")
    return ("{ library.name = aec/libspa-aec-webrtc monitor.mode = true node.latency = 1024/48000 "
            f"capture.props = {{ {cap} }} "
            f'source.props = {{ node.name = "{NODE}" node.description = "Obuntu echo-free mic" media.class = Audio/Source '
            "priority.session = 100 priority.driver = 100 } "
            f"playback.props = {{ {play} }} "
            "aec.args = { webrtc.gain_control = false webrtc.noise_suppression = false webrtc.high_pass_filter = false "
            "webrtc.extended_filter = true webrtc.delay_agnostic = true } }")


def conf_text(mic: str | None = None, sink: str | None = None) -> str:
    """The persistent drop-in: loaded inside PipeWire itself at every login."""
    return ("# Obuntu Voice: echo cancellation so you can talk over the assistant (obuntu-voice-duplex).\n"
            "# Adds ONE extra microphone ('Obuntu echo-free mic'); your default microphone, its gain and your\n"
            "# Voice Mic filter chain are not changed. Remove this file (or: obuntu-voice-duplex off) to undo.\n"
            "context.modules = [\n  { name = libpipewire-module-echo-cancel\n    args = " + module_args(mic, sink) + "\n  }\n]\n")


def client_conf_text(mic: str | None = None, sink: str | None = None) -> str:
    """A stand-alone PipeWire client (`pipewire -c FILE`, the same way filter-chain runs): loaded now, gone when stopped."""
    return ("context.properties = { log.level = 0 }\n"
            "context.spa-libs = { audio.convert.* = audioconvert/libspa-audioconvert support.* = support/libspa-support }\n"
            "context.modules = [\n"
            "  { name = libpipewire-module-rt args = { } flags = [ ifexists nofail ] }\n"
            "  { name = libpipewire-module-protocol-native }\n  { name = libpipewire-module-client-node }\n"
            "  { name = libpipewire-module-adapter }\n"
            "  { name = libpipewire-module-echo-cancel\n    args = " + module_args(mic, sink) + "\n  }\n]\n")


def runtime_dir() -> pathlib.Path:
    return pathlib.Path(os.environ.get("XDG_RUNTIME_DIR") or "/tmp") / "obuntu"


UNIT = "obuntu-echo-cancel"
_PROCS: list[subprocess.Popen] = []          # clients we started without systemd (reaped when stopped)


def _run(cmd: list[str], timeout: float = 5.0) -> subprocess.CompletedProcess[str] | None:
    try:
        return subprocess.run(cmd, capture_output=True, text=True, timeout=timeout)
    except (OSError, subprocess.TimeoutExpired):
        return None


def dump() -> list[dict[str, Any]]:
    r = _run(["pw-dump"])
    try:
        d = json.loads(r.stdout) if r and r.returncode == 0 else []
        return d if isinstance(d, list) else []
    except ValueError:
        return []


def node_names(objs: list[dict[str, Any]], media_class: str) -> list[str]:
    out = []
    for o in objs:
        p = (o.get("info") or {}).get("props") or {}
        if o.get("type") == "PipeWire:Interface:Node" and p.get("media.class") == media_class and p.get("node.name"):
            out.append(str(p["node.name"]))
    return out


def status(objs: list[dict[str, Any]] | None = None) -> dict[str, Any]:
    objs = dump() if objs is None else objs
    sources = node_names(objs, "Audio/Source")
    return {"active": NODE in sources, "persistent": user_conf_path().is_file(),
            "voice_mic_chain": VOICE_MIC in sources, "node": NODE}


def _pid_ours(pid: int, conf: pathlib.Path) -> bool:
    try:
        return str(conf) in pathlib.Path(f"/proc/{pid}/cmdline").read_bytes().decode(errors="replace")
    except OSError:
        return False


def _launch(conf: pathlib.Path) -> bool:
    """Run `pipewire -c conf` as a background client: a transient systemd user unit, or (no systemd) a detached
    process whose pid we remember. Never matches processes by name."""
    exe = shutil.which("pipewire")
    if not exe:
        return False
    if shutil.which("systemd-run") and os.environ.get("OBUNTU_DUPLEX_NO_SYSTEMD") != "1":
        r = _run(["systemd-run", "--user", f"--unit={UNIT}", "--collect", "--quiet", exe, "-c", str(conf)])
        return bool(r and r.returncode == 0)
    try:
        proc = subprocess.Popen([exe, "-c", str(conf)], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                stderr=subprocess.DEVNULL, start_new_session=True)
    except OSError:
        return False
    _PROCS.append(proc)
    (runtime_dir() / "echo-cancel.pid").write_text(str(proc.pid))
    return True


def _stop_client() -> None:
    _run(["systemctl", "--user", "stop", UNIT]) if shutil.which("systemctl") and os.environ.get("OBUNTU_DUPLEX_NO_SYSTEMD") != "1" else None
    pidf, conf = runtime_dir() / "echo-cancel.pid", runtime_dir() / "echo-cancel.conf"
    try:
        pid = int(pidf.read_text())
        if _pid_ours(pid, conf):
            os.kill(pid, signal.SIGTERM)
        pidf.unlink(missing_ok=True)
    except (OSError, ValueError):
        pass
    while _PROCS:
        pr = _PROCS.pop()
        try:
            pr.wait(timeout=3)
        except subprocess.TimeoutExpired:
            pr.kill()


def enable(persistent: bool = False, now: bool = True, objs: list[dict[str, Any]] | None = None, wait: float = 4.0) -> dict[str, Any]:
    """Turn talk-over on. Returns {"ok", "message"}."""
    objs = dump() if objs is None else objs
    mic = VOICE_MIC if VOICE_MIC in node_names(objs, "Audio/Source") else None
    if persistent:
        p = user_conf_path()
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(conf_text(mic))
    if now and NODE not in node_names(objs, "Audio/Source"):
        runtime_dir().mkdir(parents=True, exist_ok=True)
        conf = runtime_dir() / "echo-cancel.conf"
        conf.write_text(client_conf_text(mic))
        if not _launch(conf):
            return {"ok": False, "message": "Could not start the echo canceller (is PipeWire running?)"}
        t0 = time.monotonic()
        while time.monotonic() - t0 < wait:
            if NODE in node_names(dump(), "Audio/Source"):
                break
            time.sleep(0.2)
        else:
            _stop_client()
            return {"ok": False, "message": "PipeWire did not create the echo-free microphone (the echo-cancel module may be missing)"}
    return {"ok": True, "message": "Talk-over is on: Obuntu Voice listens through the echo-free microphone"
            + (" and keeps it at every login" if persistent else " until you log out")}


def disable() -> dict[str, Any]:
    _stop_client()
    try:
        user_conf_path().unlink()
    except FileNotFoundError:
        pass
    return {"ok": True, "message": "Talk-over is off"}


def record_target(objs: list[dict[str, Any]] | None = None) -> str | None:
    """The node Obuntu Voice should record from, or None (= the normal chosen microphone). Only when the setting is on
    AND the echo-free microphone really exists: never a dead target."""
    try:
        from voice import store as vs
        if not vs.get("talk_over"):
            return None
    except Exception:  # noqa: BLE001
        return None
    return NODE if NODE in node_names(dump() if objs is None else objs, "Audio/Source") else None
